//! Brankas: header, kunci, dan operasi pohon file/folder di atas log per perangkat (lihat `sync.rs`).
//!
//! Tata letak penyimpanan (di folder yang boleh disinkronkan layanan eksternal):
//! ```text
//! <brankas>/
//!   vault.hdr            header (JSON): parameter Argon2id, salt, master key terbungkus, vault_id
//!   meta/<perangkat>.nvl log operasi terenkripsi; tiap perangkat hanya menulis file miliknya
//!   blobs/<id>.nvb       isi file terenkripsi (immutable; ubah isi = blob baru)
//!   legacy/              cadangan format lama v1 (hanya ada setelah migrasi)
//! ```
//! Data lokal (tmp/, settings.json, ID perangkat, penghitung rollback) ada di `local.rs`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::crypto::{self, CryptoError, KdfParams, Key};
use crate::local::{LocalCtx, Seen};
use crate::storage::{SharedStorage, Storage};
use crate::sync::{self, Hlc, Item, Op, OwnLog, Rec, Tree, META_DIR};

pub use crate::model::{Entry, Kind};

const HDR_FILE: &str = "vault.hdr";
const IDX_FILE: &str = "vault.idx";
const IDX_BAK: &str = "vault.idx.bak";
const FORMAT_NAME: &str = "NEUNVAULT";
/// Versi 1 = indeks tunggal vault.idx. Versi 2 = log per perangkat di meta/.
pub const FORMAT_VERSION: u32 = 2;
const AAD_WRAP: &[u8] = b"neunvault/wrap/v1";
const AAD_INDEX: &[u8] = b"neunvault/index/v1";
const CTX_INDEX: &str = "neunvault 2026 index key";
const CTX_FILES: &str = "neunvault 2026 file key";
const CTX_LOG: &str = "neunvault 2026 log key";
pub const MIN_PASSWORD_LEN: usize = 8;
pub const BLOBS_DIR: &str = "blobs";

#[derive(Debug)]
pub enum VaultError {
    WrongPassword,
    NotFound,
    AlreadyExists(String),
    InvalidName(String),
    InvalidMove(&'static str),
    Corrupt(String),
    WeakPassword,
    Io(io::Error),
    Crypto(CryptoError),
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VaultError::WrongPassword => write!(f, "Password salah."),
            VaultError::NotFound => write!(f, "Item tidak ditemukan."),
            VaultError::AlreadyExists(n) => write!(f, "Sudah ada item bernama \"{n}\" di folder ini."),
            VaultError::InvalidName(m) => write!(f, "Nama tidak valid: {m}"),
            VaultError::InvalidMove(m) => write!(f, "Tidak bisa memindahkan: {m}"),
            VaultError::Corrupt(m) => write!(f, "Data brankas rusak: {m}"),
            VaultError::WeakPassword => write!(f, "Password minimal {MIN_PASSWORD_LEN} karakter."),
            VaultError::Io(e) => write!(f, "Kesalahan disk: {e}"),
            VaultError::Crypto(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for VaultError {}

impl From<io::Error> for VaultError {
    fn from(e: io::Error) -> Self {
        VaultError::Io(e)
    }
}
impl From<CryptoError> for VaultError {
    fn from(e: CryptoError) -> Self {
        VaultError::Crypto(e)
    }
}

pub type Result<T> = std::result::Result<T, VaultError>;

#[derive(Clone, Debug, PartialEq)]
pub enum SyncWarning {
    /// Log perangkat lain tampak lebih lama daripada yang pernah kita lihat.
    Rollback { device: String, seen: u64, found: u64 },
    /// Log belum lengkap (sinkronisasi belum selesai) atau rusak di ekor.
    PartialLog { device: String },
    /// Log perangkat yang pernah terlihat kini hilang.
    LogMissing { device: String },
    /// Beberapa item merujuk file yang belum tiba.
    MissingBlobs(usize),
    /// Ada perubahan untuk item yang belum terlihat pembuatannya.
    OrphanOps(usize),
}

impl fmt::Display for SyncWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SyncWarning::Rollback { device, seen, found } => write!(
                f,
                "Riwayat perangkat \"{device}\" tampak lebih lama dari yang pernah terlihat (terlihat {seen}, sekarang {found}). \
                 Bisa berarti sinkronisasi belum selesai, atau folder dipulihkan dari cadangan lama."
            ),
            SyncWarning::PartialLog { device } => {
                write!(f, "Log perangkat \"{device}\" belum lengkap; menunggu sinkronisasi selesai.")
            }
            SyncWarning::LogMissing { device } => {
                write!(f, "Log perangkat \"{device}\" yang pernah terlihat kini hilang dari folder brankas.")
            }
            SyncWarning::MissingBlobs(n) => write!(f, "{n} file belum selesai disinkronkan ke perangkat ini."),
            SyncWarning::OrphanOps(n) => write!(f, "{n} perubahan menunggu data lain yang belum tiba."),
        }
    }
}

#[derive(Clone, Debug)]
pub struct GcPolicy {
    /// Umur minimal blob yang sudah tergantikan/dihapus sebelum dibuang.
    pub superseded_secs: u64,
    /// Umur minimal blob yatim (tidak dirujuk log mana pun) sebelum dibuang.
    pub orphan_secs: u64,
}

impl Default for GcPolicy {
    fn default() -> Self {
        GcPolicy { superseded_secs: 24 * 3600, orphan_secs: 7 * 24 * 3600 }
    }
}

#[derive(Serialize, Deserialize, Clone)]
struct Header {
    format: String,
    version: u32,
    kdf: KdfParams,
    salt: String,
    wrapped_key: String,
    #[serde(default)]
    vault_id: String,
}

/// Entri indeks format lama (v1).
#[derive(Deserialize)]
struct LegacyEntry {
    id: String,
    parent: Option<String>,
    name: String,
    kind: Kind,
    size: u64,
    created: i64,
    modified: i64,
}
#[derive(Deserialize, Default)]
struct LegacyIndex {
    entries: Vec<LegacyEntry>,
}

struct Cached {
    size: u64,
    modified_ms: u64,
    recs: Vec<Rec>,
    name: String,
    max_seq: u64,
    partial: bool,
}

pub struct Vault {
    store: SharedStorage,
    local: LocalCtx,
    header: Header,
    master: Key,
    file_key: Key,
    log_key: Key,
    own: OwnLog,
    others: BTreeMap<String, Cached>,
    pending: Vec<Rec>,
    hlc: Hlc,
    tree: Tree,
    idx: HashMap<String, usize>,
    dev_names: HashMap<String, String>,
    blob_info: HashMap<String, (u64, u64)>,
    part_info: Vec<(String, u64)>,
    seen: Seen,
    complete: bool,
    pub warnings: Vec<SyncWarning>,
    /// Brankas ini baru dimigrasi dari format lama saat dibuka.
    pub migrated: bool,
    /// Lama penurunan kunci (ms), untuk indikator di perangkat lambat.
    pub kdf_ms: u128,
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// Validasi nama yang diketik pengguna.
pub fn validate_name(name: &str) -> Result<()> {
    let n = name.trim();
    if n.is_empty() {
        return Err(VaultError::InvalidName("tidak boleh kosong".into()));
    }
    if n.chars().count() > 200 {
        return Err(VaultError::InvalidName("terlalu panjang (maks 200 karakter)".into()));
    }
    if n == "." || n == ".." || n.ends_with('.') || n.ends_with(' ') {
        return Err(VaultError::InvalidName("tidak boleh berakhir dengan titik atau spasi".into()));
    }
    if let Some(c) = n.chars().find(|c| "\\/:*?\"<>|".contains(*c) || c.is_control()) {
        return Err(VaultError::InvalidName(format!("karakter '{c}' tidak diperbolehkan")));
    }
    Ok(())
}

/// Ubah nama dari sistem file luar menjadi nama yang valid di brankas.
pub fn sanitize_name(name: &str) -> String {
    let mut s: String =
        name.chars().map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() { '_' } else { c }).collect();
    s = s.trim().trim_end_matches('.').to_string();
    if s.is_empty() {
        s = "tanpa-nama".into();
    }
    s
}

/// Nama aman untuk ditulis ke disk Windows (hindari nama perangkat khusus).
pub fn fs_safe_name(name: &str) -> String {
    let base = sanitize_name(name);
    let stem = base.split('.').next().unwrap_or("").to_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"];
    let is_com_lpt = (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit();
    if reserved.contains(&stem.as_str()) || is_com_lpt {
        format!("_{base}")
    } else {
        base
    }
}

/// Hapus file lokal dengan menimpa isinya dulu (upaya terbaik; tidak menjamin pada SSD).
/// Hanya untuk file sementara di data LOKAL, bukan untuk folder brankas.
pub fn wipe_file(path: &Path) {
    if let Ok(meta) = fs::metadata(path) {
        if meta.is_file() {
            if let Ok(mut f) = fs::OpenOptions::new().write(true).open(path) {
                let zeros = vec![0u8; 64 * 1024];
                let mut left = meta.len();
                while left > 0 {
                    let n = left.min(zeros.len() as u64) as usize;
                    if f.write_all(&zeros[..n]).is_err() {
                        break;
                    }
                    left -= n as u64;
                }
                let _ = f.sync_all();
            }
        }
    }
    let _ = fs::remove_file(path);
}

pub fn wipe_dir(dir: &Path) {
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                wipe_dir(&p);
            } else {
                wipe_file(&p);
            }
        }
    }
    let _ = fs::remove_dir(dir);
}

pub fn blob_rel(id: &str) -> String {
    format!("{BLOBS_DIR}/{id}.nvb")
}
pub fn part_rel(id: &str) -> String {
    format!("{BLOBS_DIR}/{id}.part")
}

fn read_header(store: &dyn Storage) -> Result<Header> {
    let raw = store.read(HDR_FILE)?;
    let header: Header = serde_json::from_slice(&raw).map_err(|e| VaultError::Corrupt(format!("header: {e}")))?;
    if header.format != FORMAT_NAME {
        return Err(VaultError::Corrupt("format tidak dikenali".into()));
    }
    if header.version > FORMAT_VERSION {
        return Err(VaultError::Corrupt("brankas dibuat oleh versi aplikasi yang lebih baru; perbarui aplikasi".into()));
    }
    if header.version == 0 {
        return Err(VaultError::Corrupt("versi tidak dikenali".into()));
    }
    Ok(header)
}

fn write_header(store: &dyn Storage, h: &Header) -> Result<()> {
    let json = serde_json::to_vec_pretty(h).map_err(|e| VaultError::Corrupt(e.to_string()))?;
    store.write_atomic(HDR_FILE, &json)?;
    Ok(())
}

impl Vault {
    pub fn exists(store: &dyn Storage) -> bool {
        matches!(store.stat(HDR_FILE), Ok(Some(m)) if !m.is_dir)
    }

    pub fn create(store: SharedStorage, local: &LocalCtx, password: &str) -> Result<Vault> {
        Self::create_with(store, local, password, KdfParams::default())
    }

    pub fn create_with(store: SharedStorage, local: &LocalCtx, password: &str, kdf: KdfParams) -> Result<Vault> {
        if password.chars().count() < MIN_PASSWORD_LEN {
            return Err(VaultError::WeakPassword);
        }
        if Self::exists(store.as_ref()) {
            return Err(VaultError::Corrupt("brankas sudah ada di lokasi ini".into()));
        }
        store.create_dir_all(BLOBS_DIR)?;
        store.create_dir_all(META_DIR)?;
        let salt: [u8; 16] = crypto::random_array();
        let master = Key::random();
        let t0 = Instant::now();
        let kek = crypto::derive_kek(password, &salt, &kdf)?;
        let kdf_ms = t0.elapsed().as_millis();
        let wrapped = crypto::seal(&kek, AAD_WRAP, master.as_bytes());
        let header = Header {
            format: FORMAT_NAME.into(),
            version: FORMAT_VERSION,
            kdf,
            salt: crypto::hex_encode(&salt),
            wrapped_key: crypto::hex_encode(&wrapped),
            vault_id: new_id(),
        };
        write_header(store.as_ref(), &header)?;
        let mut v = Self::assemble(store, local, header, master, kdf_ms)?;
        v.load_all()?;
        Ok(v)
    }

    pub fn unlock(store: SharedStorage, local: &LocalCtx, password: &str) -> Result<Vault> {
        let mut header = read_header(store.as_ref())?;
        if header.kdf.m_kib > 1024 * 1024 || header.kdf.t > 100 || header.kdf.p > 16 {
            return Err(VaultError::Corrupt("parameter KDF tidak masuk akal".into()));
        }
        let salt = crypto::hex_decode(&header.salt).ok_or_else(|| VaultError::Corrupt("salt".into()))?;
        let wrapped = crypto::hex_decode(&header.wrapped_key).ok_or_else(|| VaultError::Corrupt("wrapped_key".into()))?;
        let t0 = Instant::now();
        let kek = crypto::derive_kek(password, &salt, &header.kdf)?;
        let kdf_ms = t0.elapsed().as_millis();
        let master_raw = crypto::open(&kek, AAD_WRAP, &wrapped).map_err(|e| match e {
            CryptoError::Authentication => VaultError::WrongPassword,
            other => other.into(),
        })?;
        let master = Key::from_bytes(&master_raw).ok_or_else(|| VaultError::Corrupt("panjang master key".into()))?;
        store.create_dir_all(BLOBS_DIR)?;
        store.create_dir_all(META_DIR)?;

        let legacy = header.version == 1;
        let legacy_recs = if legacy { Some(Self::migrate_v1(store.as_ref(), &mut header, &master)?) } else { None };
        if header.vault_id.is_empty() {
            return Err(VaultError::Corrupt("vault_id kosong".into()));
        }
        let mut v = Self::assemble(store, local, header, master, kdf_ms)?;
        v.load_all()?;
        if let Some(recs) = legacy_recs {
            // Idempoten: bila perangkat lain sudah memigrasikan, operasi yang sama menghasilkan keadaan yang sama.
            v.migrated = true;
            for r in recs {
                v.hlc = v.hlc.max(r.hlc);
                v.push_rec(r);
            }
            v.save()?;
            v.rebuild();
        }
        let _ = v.gc(&GcPolicy::default());
        Ok(v)
    }

    fn assemble(store: SharedStorage, local: &LocalCtx, header: Header, master: Key, kdf_ms: u128) -> Result<Vault> {
        let file_key = master.derive(CTX_FILES);
        let log_key = master.derive(CTX_LOG);
        let seen = Seen::load(local, &header.vault_id);
        let own = OwnLog::empty(&local.device.id, &local.device.name, seen.get(&local.device.id) + 1);
        Ok(Vault {
            store,
            local: local.clone(),
            header,
            master,
            file_key,
            log_key,
            own,
            others: BTreeMap::new(),
            pending: vec![],
            hlc: Hlc::default(),
            tree: Tree::default(),
            idx: HashMap::new(),
            dev_names: HashMap::new(),
            blob_info: HashMap::new(),
            part_info: vec![],
            seen,
            complete: false,
            warnings: vec![],
            migrated: false,
            kdf_ms,
        })
    }

    // ------------------------------------------------------------ migrasi v1 -> v2
    /// Cadangkan berkas lama, tulis header v2, dan kembalikan operasi yang menyalin seluruh pohon lama.
    fn migrate_v1(store: &dyn Storage, header: &mut Header, master: &Key) -> Result<Vec<Rec>> {
        let index_key = master.derive(CTX_INDEX);
        let read = |name: &str| -> Result<(Vec<u8>, LegacyIndex)> {
            let data = store.read(name)?;
            let json = crypto::open(&index_key, AAD_INDEX, &data)?;
            let idx = serde_json::from_slice(&json).map_err(|e| VaultError::Corrupt(format!("indeks lama: {e}")))?;
            Ok((data, idx))
        };
        let (raw_idx, idx) = match read(IDX_FILE) {
            Ok(x) => x,
            Err(first) => read(IDX_BAK).map_err(|_| first)?,
        };
        // Cadangan dulu, baru ubah apa pun.
        store.create_dir_all("legacy")?;
        store.write_atomic("legacy/vault.hdr.v1", &store.read(HDR_FILE)?)?;
        store.write_atomic("legacy/vault.idx.v1", &raw_idx)?;
        if let Ok(b) = store.read(IDX_BAK) {
            store.write_atomic("legacy/vault.idx.bak.v1", &b)?;
        }
        if header.vault_id.is_empty() {
            header.vault_id = new_id();
        }
        header.version = FORMAT_VERSION;
        write_header(store, header)?;
        let _ = store.remove(IDX_FILE);
        let _ = store.remove(IDX_BAK);

        // Cap waktu deterministik agar dua perangkat yang bermigrasi bersamaan menghasilkan keadaan sama.
        let mut recs = vec![];
        let mut entries = idx.entries;
        entries.sort_by(|a, b| a.id.cmp(&b.id));
        for (i, e) in entries.into_iter().enumerate() {
            let hlc = Hlc { wall: (e.created.max(0) as u64) * 1000, ctr: (i as u32) * 2 };
            recs.push(Rec {
                seq: 0,
                hlc,
                id: e.id.clone(),
                op: Op::Create { kind: e.kind, parent: e.parent, name: e.name, created: e.created },
            });
            if e.kind == Kind::File {
                recs.push(Rec {
                    seq: 0,
                    hlc: Hlc { wall: hlc.wall, ctr: hlc.ctr + 1 },
                    id: e.id.clone(),
                    op: Op::Content { blob: e.id, size: e.size, base: None, modified: e.modified },
                });
            }
        }
        Ok(recs)
    }

    // ------------------------------------------------------------ muat / segarkan
    fn load_all(&mut self) -> Result<()> {
        let dev = self.own.dev.clone();
        // Log milik sendiri: lanjutkan dari disk bila ada.
        let own_rel = OwnLog::rel(&dev);
        let min_next = self.seen.get(&dev) + 1;
        match self.store.read(&own_rel) {
            Ok(raw) => {
                let p = sync::parse_log(&self.log_key, &dev, &raw);
                let found = p.max_seq;
                if found < self.seen.get(&dev) && !p.partial {
                    self.warnings.push(SyncWarning::Rollback { device: self.own.name.clone(), seen: self.seen.get(&dev), found });
                }
                self.own = OwnLog::resume(&dev, &self.own.name.clone(), &raw, p, min_next);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        self.reload_others()?;
        Ok(())
    }

    /// Baca ulang log perangkat lain. Mengembalikan true bila ada yang berubah.
    fn reload_others(&mut self) -> Result<bool> {
        let files = self.store.list(META_DIR)?;
        let mut changed = false;
        let mut present: HashSet<String> = HashSet::new();
        let mut warnings: Vec<SyncWarning> = vec![];
        for f in files.iter().filter(|f| !f.is_dir && f.name.ends_with(".nvl")) {
            let dev = f.name.trim_end_matches(".nvl").to_string();
            if dev == self.own.dev || dev.is_empty() || !dev.chars().all(|c| c.is_ascii_alphanumeric()) {
                continue;
            }
            present.insert(dev.clone());
            if let Some(c) = self.others.get(&dev) {
                if c.size == f.size && c.modified_ms == f.modified_ms && !c.partial {
                    continue;
                }
            }
            // Baca; gagal baca sementara (sedang disinkronkan) tidak boleh menjatuhkan aplikasi.
            let raw = match self.store.read(&format!("{META_DIR}/{}", f.name)) {
                Ok(r) => r,
                Err(_) => {
                    warnings.push(SyncWarning::PartialLog { device: dev.chars().take(6).collect() });
                    continue;
                }
            };
            let p = sync::parse_log(&self.log_key, &dev, &raw);
            let name = p.header.as_ref().map(|h| h.name.clone()).unwrap_or_else(|| dev.chars().take(6).collect());
            let new = Cached { size: f.size, modified_ms: f.modified_ms, recs: p.recs, name, max_seq: p.max_seq, partial: p.partial };
            // Bila log yang tadinya lebih panjang kini terbaca lebih pendek, pertahankan yang lebih lengkap
            // sambil memberi tahu pengguna (bisa sinkronisasi setengah jalan atau rollback).
            let keep_old = self.others.get(&dev).is_some_and(|o| o.recs.len() > new.recs.len());
            if keep_old {
                let old = self.others.get(&dev).unwrap();
                if new.partial {
                    warnings.push(SyncWarning::PartialLog { device: old.name.clone() });
                } else {
                    warnings.push(SyncWarning::Rollback { device: old.name.clone(), seen: old.max_seq, found: new.max_seq });
                }
                continue;
            }
            self.others.insert(dev.clone(), new);
            changed = true;
        }
        // Log yang pernah terlihat tetapi hilang.
        for (dev, seq) in self.seen.0.clone() {
            if dev != self.own.dev && seq > 0 && !present.contains(&dev) {
                let name = self.others.get(&dev).map(|c| c.name.clone()).unwrap_or_else(|| dev.chars().take(6).collect());
                warnings.push(SyncWarning::LogMissing { device: name });
            }
        }
        // Peringatan rollback/partial per perangkat berdasarkan keadaan terbaru.
        let mut seen_changed = false;
        for (dev, c) in &self.others {
            if c.partial {
                warnings.push(SyncWarning::PartialLog { device: c.name.clone() });
            } else if c.max_seq < self.seen.get(dev) {
                warnings.push(SyncWarning::Rollback { device: c.name.clone(), seen: self.seen.get(dev), found: c.max_seq });
            }
            seen_changed |= self.seen.raise(dev, c.max_seq);
        }
        seen_changed |= self.seen.raise(&self.own.dev.clone(), self.own.next_seq.saturating_sub(1));
        if seen_changed {
            self.seen.save(&self.local, &self.header.vault_id);
        }
        warnings.dedup();
        self.warnings = warnings;
        // Blob + HLC + pohon.
        self.scan_blobs();
        let max_hlc = self
            .others
            .values()
            .flat_map(|c| c.recs.iter().map(|r| r.hlc))
            .chain(self.own.recs.iter().chain(self.pending.iter()).map(|r| r.hlc))
            .max()
            .unwrap_or_default();
        self.hlc = self.hlc.max(max_hlc);
        let before = self.tree.entries.len();
        let before_pending = self.tree.entries.iter().filter(|e| e.pending).count();
        self.rebuild();
        self.complete = !self.warnings.iter().any(|w| {
            matches!(w, SyncWarning::PartialLog { .. } | SyncWarning::LogMissing { .. } | SyncWarning::Rollback { .. })
        }) && self.tree.orphan_ops == 0;
        if self.tree.orphan_ops > 0 {
            self.warnings.push(SyncWarning::OrphanOps(self.tree.orphan_ops));
        }
        let missing = self.tree.entries.iter().filter(|e| e.pending).count();
        if missing > 0 {
            self.warnings.push(SyncWarning::MissingBlobs(missing));
        }
        Ok(changed || before != self.tree.entries.len() || before_pending != missing)
    }

    /// Segarkan dari folder brankas (setelah sinkronisasi). True bila tampilan berubah.
    pub fn refresh(&mut self) -> Result<bool> {
        self.save()?;
        self.reload_others()
    }

    fn scan_blobs(&mut self) {
        self.blob_info.clear();
        self.part_info.clear();
        if let Ok(list) = self.store.list(BLOBS_DIR) {
            for f in list.into_iter().filter(|f| !f.is_dir) {
                if let Some(id) = f.name.strip_suffix(".nvb") {
                    self.blob_info.insert(id.to_string(), (f.size, f.modified_ms));
                } else if f.name.ends_with(".part") {
                    self.part_info.push((f.name, f.modified_ms));
                }
            }
        }
    }

    fn rebuild(&mut self) {
        let mut items: Vec<Item> = Vec::new();
        self.dev_names.clear();
        for (dev, c) in &self.others {
            self.dev_names.insert(dev.clone(), c.name.clone());
            items.extend(c.recs.iter().map(|r| Item { dev: dev.clone(), rec: r.clone() }));
        }
        self.dev_names.insert(self.own.dev.clone(), self.own.name.clone());
        items.extend(self.own.recs.iter().chain(self.pending.iter()).map(|r| Item { dev: self.own.dev.clone(), rec: r.clone() }));
        let mut tree = sync::merge(&items, &self.dev_names);
        for e in tree.entries.iter_mut() {
            if e.kind == Kind::File && !e.blob.is_empty() {
                let ok = self.blob_info.get(&e.blob).is_some_and(|(sz, _)| *sz == crypto::encrypted_len(e.size));
                e.pending = !ok;
            }
        }
        self.idx = tree.entries.iter().enumerate().map(|(i, e)| (e.id.clone(), i)).collect();
        self.tree = tree;
    }

    // ------------------------------------------------------------ penulisan
    fn tick(&mut self) -> Hlc {
        let w = now_ms();
        if w > self.hlc.wall {
            self.hlc = Hlc { wall: w, ctr: 0 };
        } else {
            self.hlc.ctr += 1;
        }
        self.hlc
    }

    fn op(&mut self, id: &str, op: Op) -> Rec {
        let hlc = self.tick();
        let seq = self.own.next_seq;
        self.own.next_seq += 1;
        Rec { seq, hlc, id: id.to_string(), op }
    }

    fn push_op(&mut self, id: &str, op: Op) {
        let r = self.op(id, op);
        self.pending.push(r);
    }

    /// Dipakai migrasi: rekaman dengan HLC tetap, nomor urut diberikan di sini.
    fn push_rec(&mut self, mut r: Rec) {
        r.seq = self.own.next_seq;
        self.own.next_seq += 1;
        self.pending.push(r);
    }

    /// Tulis operasi yang tertunda ke log milik perangkat ini (atomik, hanya file milik sendiri).
    pub fn save(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let bytes = self.own.encode_with(&self.log_key, &self.pending);
        self.store.write_atomic(&OwnLog::rel(&self.own.dev), &bytes)?;
        let new = std::mem::take(&mut self.pending);
        self.own.commit(bytes, new);
        if self.own.needs_compaction() {
            let (b, kept) = self.own.compacted(&self.log_key);
            if self.store.write_atomic(&OwnLog::rel(&self.own.dev), &b).is_ok() {
                self.own.replace(b, kept);
            }
        }
        if self.seen.raise(&self.own.dev.clone(), self.own.next_seq.saturating_sub(1)) {
            self.seen.save(&self.local, &self.header.vault_id);
        }
        Ok(())
    }

    pub fn has_unsaved(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn change_password(&mut self, old: &str, new: &str) -> Result<()> {
        if new.chars().count() < MIN_PASSWORD_LEN {
            return Err(VaultError::WeakPassword);
        }
        let salt = crypto::hex_decode(&self.header.salt).ok_or_else(|| VaultError::Corrupt("salt".into()))?;
        let wrapped = crypto::hex_decode(&self.header.wrapped_key).ok_or_else(|| VaultError::Corrupt("wrapped_key".into()))?;
        let old_kek = crypto::derive_kek(old, &salt, &self.header.kdf)?;
        crypto::open(&old_kek, AAD_WRAP, &wrapped).map_err(|e| match e {
            CryptoError::Authentication => VaultError::WrongPassword,
            other => other.into(),
        })?;
        let kdf = KdfParams { ..self.header.kdf.clone() };
        let new_salt: [u8; 16] = crypto::random_array();
        let new_kek = crypto::derive_kek(new, &new_salt, &kdf)?;
        let new_wrapped = crypto::seal(&new_kek, AAD_WRAP, self.master.as_bytes());
        self.header.kdf = kdf;
        self.header.salt = crypto::hex_encode(&new_salt);
        self.header.wrapped_key = crypto::hex_encode(&new_wrapped);
        write_header(self.store.as_ref(), &self.header)
    }

    // ------------------------------------------------------------ akses
    pub fn store(&self) -> SharedStorage {
        self.store.clone()
    }
    pub fn local(&self) -> &LocalCtx {
        &self.local
    }
    pub fn vault_id(&self) -> &str {
        &self.header.vault_id
    }
    pub fn device_name(&self) -> &str {
        &self.own.name
    }
    pub fn tmp_dir(&self) -> PathBuf {
        self.local.tmp_dir()
    }
    pub fn file_key(&self) -> Key {
        self.file_key.clone()
    }
    pub fn entries(&self) -> &[Entry] {
        &self.tree.entries
    }
    pub fn conflict_count(&self) -> usize {
        self.tree.conflicts
    }
    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.idx.get(id).map(|i| &self.tree.entries[*i])
    }

    pub fn children(&self, parent: Option<&str>) -> Vec<&Entry> {
        self.tree.entries.iter().filter(|e| e.parent.as_deref() == parent).collect()
    }

    /// Rantai folder dari root sampai `id` (inklusif).
    pub fn breadcrumb(&self, id: Option<&str>) -> Vec<&Entry> {
        let mut out = Vec::new();
        let mut cur = id.and_then(|i| self.get(i));
        while let Some(e) = cur {
            out.push(e);
            cur = e.parent.as_deref().and_then(|p| self.get(p));
            if out.len() > 4096 {
                break;
            }
        }
        out.reverse();
        out
    }

    /// Apakah `id` berada di dalam (atau sama dengan) `ancestor`?
    pub fn is_within(&self, id: &str, ancestor: &str) -> bool {
        let mut cur = Some(id);
        let mut guard = 0;
        while let Some(c) = cur {
            if c == ancestor {
                return true;
            }
            cur = self.get(c).and_then(|e| e.parent.as_deref());
            guard += 1;
            if guard > 4096 {
                break;
            }
        }
        false
    }

    /// Semua keturunan (tidak termasuk dirinya).
    pub fn descendants(&self, id: &str) -> Vec<&Entry> {
        let mut out = Vec::new();
        let mut stack = vec![id.to_string()];
        while let Some(p) = stack.pop() {
            for c in self.children(Some(&p)) {
                if c.is_folder() {
                    stack.push(c.id.clone());
                }
                out.push(c);
            }
        }
        out
    }

    pub fn name_taken(&self, parent: Option<&str>, name: &str, except: Option<&str>) -> bool {
        let lower = name.to_lowercase();
        self.children(parent).iter().any(|e| Some(e.id.as_str()) != except && e.name.to_lowercase() == lower)
    }

    /// "laporan.pdf" -> "laporan (2).pdf" bila bentrok.
    #[allow(dead_code)]
    pub fn unique_name(&self, parent: Option<&str>, name: &str) -> String {
        if !self.name_taken(parent, name, None) {
            return name.to_string();
        }
        let (stem, ext) = crate::model::split_ext(name);
        for i in 2.. {
            let cand = format!("{stem} ({i}){ext}");
            if !self.name_taken(parent, &cand, None) {
                return cand;
            }
        }
        unreachable!()
    }

    pub fn stats(&self) -> (usize, usize, u64) {
        let mut files = 0;
        let mut folders = 0;
        let mut bytes = 0;
        for e in &self.tree.entries {
            if e.is_folder() {
                folders += 1;
            } else {
                files += 1;
                bytes += e.size;
            }
        }
        (files, folders, bytes)
    }

    // ------------------------------------------------------------ mutasi
    pub fn create_folder(&mut self, parent: Option<&str>, name: &str) -> Result<String> {
        validate_name(name)?;
        let name = name.trim().to_string();
        if let Some(p) = parent {
            if self.get(p).is_none_or(|e| !e.is_folder()) {
                return Err(VaultError::NotFound);
            }
        }
        if self.name_taken(parent, &name, None) {
            return Err(VaultError::AlreadyExists(name));
        }
        let id = new_id();
        self.push_op(&id, Op::Create { kind: Kind::Folder, parent: parent.map(str::to_string), name, created: now() });
        self.rebuild();
        Ok(id)
    }

    /// Catat blob yang baru kita tulis sendiri agar tidak dianggap "belum tersinkron".
    fn note_blob(&mut self, blob: &str) {
        if let Ok(Some(m)) = self.store.stat(&blob_rel(blob)) {
            self.blob_info.insert(blob.to_string(), (m.size, m.modified_ms));
        }
    }

    /// Daftarkan file yang blob-nya (`entry.blob`) sudah tertulis utuh di folder brankas.
    pub fn insert_file(&mut self, entry: Entry) {
        self.note_blob(&entry.blob.clone());
        self.push_op(
            &entry.id,
            Op::Create { kind: Kind::File, parent: entry.parent.clone(), name: entry.name.clone(), created: entry.created },
        );
        self.push_op(&entry.id, Op::Content { blob: entry.blob.clone(), size: entry.size, base: None, modified: entry.modified });
        self.rebuild();
    }

    /// Ganti isi file dengan blob BARU (blob lama dibuang oleh GC setelah tidak dirujuk).
    pub fn replace_content(&mut self, id: &str, blob: &str, size: u64) -> Result<()> {
        let base = self.get(id).ok_or(VaultError::NotFound)?.blob.clone();
        let base = if base.is_empty() { None } else { Some(base) };
        self.note_blob(blob);
        self.push_op(id, Op::Content { blob: blob.to_string(), size, base, modified: now() });
        self.rebuild();
        Ok(())
    }

    pub fn rename(&mut self, id: &str, new_name: &str) -> Result<()> {
        validate_name(new_name)?;
        let new_name = new_name.trim().to_string();
        let parent = self.get(id).ok_or(VaultError::NotFound)?.parent.clone();
        if self.name_taken(parent.as_deref(), &new_name, Some(id)) {
            return Err(VaultError::AlreadyExists(new_name));
        }
        self.push_op(id, Op::Rename { name: new_name });
        self.rebuild();
        Ok(())
    }

    /// Pindahkan item ke folder `target` (None = root). Mengembalikan jumlah yang berhasil.
    pub fn move_entries(&mut self, ids: &[String], target: Option<&str>) -> Result<usize> {
        if let Some(t) = target {
            if self.get(t).is_none_or(|e| !e.is_folder()) {
                return Err(VaultError::NotFound);
            }
        }
        for id in ids {
            let e = self.get(id).ok_or(VaultError::NotFound)?;
            if let Some(t) = target {
                if e.is_folder() && self.is_within(t, id) {
                    return Err(VaultError::InvalidMove("folder tidak bisa dipindah ke dalam dirinya sendiri"));
                }
            }
            if e.parent.as_deref() != target && self.name_taken(target, &e.name, None) {
                return Err(VaultError::AlreadyExists(e.name.clone()));
            }
        }
        let mut moved = 0;
        for id in ids {
            let same = self.get(id).map(|e| e.parent.as_deref() == target).unwrap_or(true);
            if same {
                continue;
            }
            self.push_op(id, Op::Move { parent: target.map(str::to_string) });
            moved += 1;
        }
        self.rebuild();
        Ok(moved)
    }

    /// Hapus (rekursif) lewat tombstone. Blob dibuang GC setelah tidak dirujuk. Mengembalikan jumlah file.
    pub fn delete(&mut self, ids: &[String]) -> Result<usize> {
        let mut to_remove: Vec<String> = Vec::new();
        for id in ids {
            let e = self.get(id).ok_or(VaultError::NotFound)?;
            to_remove.push(e.id.clone());
            if e.is_folder() {
                to_remove.extend(self.descendants(id).iter().map(|d| d.id.clone()));
            }
        }
        to_remove.sort();
        to_remove.dedup();
        let files = to_remove.iter().filter(|id| self.get(id).is_some_and(|e| !e.is_folder())).count();
        for id in &to_remove {
            self.push_op(id, Op::Delete);
        }
        self.rebuild();
        Ok(files)
    }

    // ------------------------------------------------------------ pembersihan blob
    /// Buang blob yang sudah tidak dipakai. Hanya jalan bila SEMUA log terbaca utuh,
    /// dan memakai masa tenggang agar blob yang log-nya belum tiba tidak ikut terhapus.
    pub fn gc(&mut self, policy: &GcPolicy) -> usize {
        if !self.complete || !self.pending.is_empty() {
            return 0;
        }
        self.scan_blobs();
        let now = now_ms();
        let mut removed = 0;
        let victims: Vec<String> = self
            .blob_info
            .iter()
            .filter(|(id, (_, mtime))| {
                if self.tree.live_blobs.contains(*id) || *mtime == 0 {
                    return false;
                }
                let age = now.saturating_sub(*mtime) / 1000;
                let need = if self.tree.known_blobs.contains(*id) { policy.superseded_secs } else { policy.orphan_secs };
                age >= need
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in victims {
            if self.store.remove(&blob_rel(&id)).is_ok() {
                removed += 1;
            }
        }
        for (name, mtime) in self.part_info.clone() {
            if mtime != 0 && now.saturating_sub(mtime) / 1000 >= 24 * 3600 {
                let _ = self.store.remove(&format!("{BLOBS_DIR}/{name}"));
            }
        }
        if removed > 0 {
            self.scan_blobs();
        }
        removed
    }
}

#[cfg(test)]
#[path = "vault_tests.rs"]
mod tests;
