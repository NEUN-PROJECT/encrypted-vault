//! Pekerjaan berat (enkripsi/dekripsi file) di thread terpisah supaya UI tetap responsif.
//! Semua akses ke folder brankas lewat `Storage`; `std::fs` hanya dipakai untuk file LOKAL
//! (sumber impor desktop dan folder sementara hasil dekripsi).

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use std::sync::Arc;
use std::thread;

use crate::crypto::{self, CryptoError, Key};
use crate::model::split_ext;
use crate::storage::SharedStorage;
use crate::vault::{self, blob_rel, part_rel, Entry, Kind, Vault};

#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancel: AtomicBool,
}

impl Progress {
    pub fn fraction(&self) -> f32 {
        let t = self.total.load(Ordering::Relaxed);
        if t == 0 {
            return 0.0;
        }
        (self.done.load(Ordering::Relaxed) as f32 / t as f32).clamp(0.0, 1.0)
    }
}

pub enum Event {
    /// Satu file selesai dienkripsi; UI harus memasukkannya ke brankas.
    FileImported { entry: Entry },
    ImportFinished { job: u64, ok: usize, failed: Vec<String>, cancelled: bool },
    ExportFinished { job: u64, ok: usize, failed: Vec<String>, cancelled: bool, dest: String },
    Opened { id: String, path: PathBuf },
    OpenFailed { name: String, error: String },
    /// Folder brankas berubah di disk (file watcher / tombol Segarkan).
    FolderChanged,
}

#[derive(Clone)]
pub struct Notifier {
    pub tx: std::sync::mpsc::Sender<Event>,
    pub ctx: eframe::egui::Context,
}

impl Notifier {
    pub fn send(&self, e: Event) {
        let _ = self.tx.send(e);
        self.ctx.request_repaint();
    }
}

/// Sumber isi file untuk diimpor: path lokal (desktop) atau pembuka stream kustom (mis. content:// Android).
#[derive(Clone)]
pub enum Source {
    Path(PathBuf),
    Custom(Arc<dyn Fn() -> io::Result<Box<dyn Read + Send>> + Send + Sync>),
}

impl Source {
    pub fn open(&self) -> io::Result<Box<dyn Read + Send>> {
        match self {
            Source::Path(p) => Ok(Box::new(BufReader::with_capacity(256 * 1024, File::open(p)?))),
            Source::Custom(f) => f(),
        }
    }
}

// ------------------------------------------------------------------ blob
/// Enkripsi `input` ke blob baru `blob_id` (tulis .part lalu rename -> utuh atau tidak ada).
pub fn write_blob(
    store: &SharedStorage,
    key: &Key,
    blob_id: &str,
    input: impl Read,
    progress: &Progress,
) -> Result<u64, CryptoError> {
    let part = part_rel(blob_id);
    let w = store.create(&part)?;
    let mut w = w;
    let res = crypto::encrypt_stream(key, blob_id.as_bytes(), input, &mut w, &mut |n| {
        progress.done.fetch_add(n, Ordering::Relaxed);
        !progress.cancel.load(Ordering::Relaxed)
    });
    let res = res.and_then(|n| w.finish().map(|_| n).map_err(CryptoError::from));
    match res {
        Ok(n) => {
            if let Err(e) = store.rename(&part, &blob_rel(blob_id)) {
                let _ = store.remove(&part);
                return Err(e.into());
            }
            Ok(n)
        }
        Err(e) => {
            let _ = store.remove(&part);
            Err(e)
        }
    }
}

/// Simpan isi file lokal sebagai blob baru (dipakai saat menyimpan perubahan file yang dibuka).
pub fn write_blob_from_path(store: &SharedStorage, key: &Key, blob_id: &str, src: &Path) -> Result<u64, CryptoError> {
    let f = BufReader::with_capacity(256 * 1024, File::open(src)?);
    write_blob(store, key, blob_id, f, &Progress::default())
}

fn read_blob_to(
    store: &SharedStorage,
    key: &Key,
    blob_id: &str,
    out: impl io::Write,
    progress: &Progress,
) -> Result<u64, CryptoError> {
    let input = store.open_read(&blob_rel(blob_id))?;
    crypto::decrypt_stream(key, blob_id.as_bytes(), input, out, &mut |n| {
        progress.done.fetch_add(n, Ordering::Relaxed);
        !progress.cancel.load(Ordering::Relaxed)
    })
}

// ------------------------------------------------------------------ impor
pub struct ImportItem {
    pub src: Source,
    pub id: String,
    pub blob: String,
    pub parent: Option<String>,
    pub name: String,
}

pub struct ImportPlan {
    pub items: Vec<ImportItem>,
    pub total: u64,
    pub skipped: Vec<String>,
    pub folders_created: usize,
}

/// Susun rencana impor dari path lokal: folder dibuat langsung, file dikerjakan thread.
pub fn plan_import(vault: &mut Vault, paths: &[PathBuf], parent: Option<&str>) -> ImportPlan {
    let mut plan = ImportPlan { items: vec![], total: 0, skipped: vec![], folders_created: 0 };
    let mut reserved: HashSet<(Option<String>, String)> = HashSet::new();
    for p in paths {
        plan_path(vault, p, parent.map(str::to_string), &mut plan, &mut reserved, 0);
    }
    plan
}

/// Susun rencana impor dari sumber yang sudah dienumerasi (Android: hasil ACTION_OPEN_DOCUMENT).
pub fn plan_import_sources(vault: &Vault, files: Vec<(String, u64, Source)>, parent: Option<&str>) -> ImportPlan {
    let mut plan = ImportPlan { items: vec![], total: 0, skipped: vec![], folders_created: 0 };
    let mut reserved = HashSet::new();
    for (raw, size, src) in files {
        let parent = parent.map(str::to_string);
        let name = reserve_name(vault, &parent, &raw, &mut reserved);
        plan.total += size;
        plan.items.push(ImportItem { src, id: vault::new_id(), blob: vault::new_id(), parent, name });
    }
    plan
}

fn reserve_name(vault: &Vault, parent: &Option<String>, raw: &str, reserved: &mut HashSet<(Option<String>, String)>) -> String {
    let base = vault::sanitize_name(raw);
    let (stem, ext) = split_ext(&base);
    let mut cand = base.clone();
    let mut i = 2;
    loop {
        let key = (parent.clone(), cand.to_lowercase());
        if !vault.name_taken(parent.as_deref(), &cand, None) && !reserved.contains(&key) {
            reserved.insert(key);
            return cand;
        }
        cand = format!("{stem} ({i}){ext}");
        i += 1;
    }
}

fn plan_path(
    vault: &mut Vault,
    path: &Path,
    parent: Option<String>,
    plan: &mut ImportPlan,
    reserved: &mut HashSet<(Option<String>, String)>,
    depth: usize,
) {
    let shown = path.display().to_string();
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) => {
            plan.skipped.push(format!("{shown} ({e})"));
            return;
        }
    };
    if meta.file_type().is_symlink() {
        plan.skipped.push(format!("{shown} (tautan simbolik dilewati)"));
        return;
    }
    let raw_name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "tanpa-nama".into());
    if meta.is_dir() {
        if depth > 64 {
            plan.skipped.push(format!("{shown} (terlalu dalam)"));
            return;
        }
        let name = reserve_name(vault, &parent, &raw_name, reserved);
        match vault.create_folder(parent.as_deref(), &name) {
            Ok(id) => {
                plan.folders_created += 1;
                let mut kids: Vec<PathBuf> = match fs::read_dir(path) {
                    Ok(rd) => rd.flatten().map(|e| e.path()).collect(),
                    Err(e) => {
                        plan.skipped.push(format!("{shown} ({e})"));
                        return;
                    }
                };
                kids.sort();
                for k in kids {
                    plan_path(vault, &k, Some(id.clone()), plan, reserved, depth + 1);
                }
            }
            Err(e) => plan.skipped.push(format!("{shown} ({e})")),
        }
    } else if meta.is_file() {
        let name = reserve_name(vault, &parent, &raw_name, reserved);
        plan.total += meta.len();
        plan.items.push(ImportItem {
            src: Source::Path(path.to_path_buf()),
            id: vault::new_id(),
            blob: vault::new_id(),
            parent,
            name,
        });
    } else {
        plan.skipped.push(format!("{shown} (bukan file biasa)"));
    }
}

pub fn spawn_import(
    notifier: Notifier,
    job: u64,
    key: Key,
    store: SharedStorage,
    items: Vec<ImportItem>,
    progress: Arc<Progress>,
    skipped: Vec<String>,
) {
    thread::spawn(move || {
        let mut ok = 0;
        let mut failed = skipped;
        let mut cancelled = false;
        for it in items {
            if progress.cancel.load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            let res = it.src.open().map_err(CryptoError::from).and_then(|r| write_blob(&store, &key, &it.blob, r, &progress));
            match res {
                Ok(size) => {
                    let t = vault::now();
                    ok += 1;
                    notifier.send(Event::FileImported {
                        entry: Entry {
                            id: it.id,
                            parent: it.parent,
                            name: it.name,
                            kind: Kind::File,
                            size,
                            created: t,
                            modified: t,
                            blob: it.blob,
                            pending: false,
                            conflict: false,
                        },
                    });
                }
                Err(e) => {
                    if progress.cancel.load(Ordering::Relaxed) {
                        cancelled = true;
                        break;
                    }
                    failed.push(format!("{} ({e})", it.name));
                }
            }
        }
        notifier.send(Event::ImportFinished { job, ok, failed, cancelled });
    });
}

// ----------------------------------------------------------------- ekspor
pub struct ExportItem {
    pub blob: String,
    pub dest_rel: String,
    pub name: String,
}

pub struct ExportPlan {
    pub dirs: Vec<String>,
    pub items: Vec<ExportItem>,
    pub total: u64,
}

fn free_rel(dest: &SharedStorage, dir: &str, name: &str, reserved: &mut HashSet<String>) -> String {
    let safe = vault::fs_safe_name(name);
    let join = |n: &str| if dir.is_empty() { n.to_string() } else { format!("{dir}/{n}") };
    let mut cand = join(&safe);
    let taken = |c: &str, r: &HashSet<String>| r.contains(&c.to_lowercase()) || dest.stat(c).ok().flatten().is_some();
    if !taken(&cand, reserved) {
        reserved.insert(cand.to_lowercase());
        return cand;
    }
    let (stem, ext) = split_ext(&safe);
    for i in 2.. {
        cand = join(&format!("{stem} ({i}){ext}"));
        if !taken(&cand, reserved) {
            reserved.insert(cand.to_lowercase());
            return cand;
        }
    }
    unreachable!()
}

/// `dest` = akar tujuan ekspor (folder lokal atau pohon dokumen SAF).
pub fn plan_export(vault: &Vault, ids: &[String], dest: &SharedStorage) -> ExportPlan {
    let mut plan = ExportPlan { dirs: vec![], items: vec![], total: 0 };
    let mut reserved = HashSet::new();
    for id in ids {
        if let Some(e) = vault.get(id) {
            plan_export_entry(vault, e, "", dest, &mut plan, &mut reserved);
        }
    }
    plan
}

fn plan_export_entry(vault: &Vault, e: &Entry, dir: &str, dest: &SharedStorage, plan: &mut ExportPlan, reserved: &mut HashSet<String>) {
    let target = free_rel(dest, dir, &e.name, reserved);
    if e.is_folder() {
        plan.dirs.push(target.clone());
        for c in vault.children(Some(&e.id)) {
            plan_export_entry(vault, c, &target, dest, plan, reserved);
        }
    } else {
        plan.total += e.size;
        plan.items.push(ExportItem { blob: e.blob.clone(), dest_rel: target, name: e.name.clone() });
    }
}

pub fn spawn_export(
    notifier: Notifier,
    job: u64,
    key: Key,
    store: SharedStorage,
    plan: ExportPlan,
    dest: SharedStorage,
    progress: Arc<Progress>,
) {
    thread::spawn(move || {
        let mut failed = Vec::new();
        let mut ok = 0;
        let mut cancelled = false;
        for d in &plan.dirs {
            if let Err(e) = dest.create_dir_all(d) {
                failed.push(format!("{d} ({e})"));
            }
        }
        for it in plan.items {
            if progress.cancel.load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            let part = format!("{}.nvpart", it.dest_rel);
            let res = (|| -> Result<(), String> {
                let mut w = dest.create(&part).map_err(|e| e.to_string())?;
                read_blob_to(&store, &key, &it.blob, &mut w, &progress).map_err(|e| e.to_string())?;
                w.finish().map_err(|e| e.to_string())?;
                dest.rename(&part, &it.dest_rel).map_err(|e| e.to_string())
            })();
            match res {
                Ok(()) => ok += 1,
                Err(e) => {
                    let _ = dest.remove(&part);
                    if progress.cancel.load(Ordering::Relaxed) {
                        cancelled = true;
                        break;
                    }
                    failed.push(format!("{} ({e})", it.name));
                }
            }
        }
        notifier.send(Event::ExportFinished { job, ok, failed, cancelled, dest: dest.describe() });
    });
}

// ------------------------------------------------------------------ buka
/// Dekripsi ke folder sementara LOKAL lalu kirim `Opened` agar UI membukanya.
pub fn spawn_open(notifier: Notifier, key: Key, entry: Entry, store: SharedStorage, tmp_root: PathBuf) {
    thread::spawn(move || {
        let dir = tmp_root.join(vault::new_id());
        let result = (|| -> Result<PathBuf, String> {
            if entry.pending {
                return Err("file ini belum selesai disinkronkan ke perangkat ini; coba lagi nanti".into());
            }
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let dest = dir.join(vault::fs_safe_name(&entry.name));
            let out = BufWriter::with_capacity(256 * 1024, File::create(&dest).map_err(|e| e.to_string())?);
            read_blob_to(&store, &key, &entry.blob, out, &Progress::default()).map_err(|e| e.to_string())?;
            Ok(dest)
        })();
        match result {
            Ok(path) => notifier.send(Event::Opened { id: entry.id, path }),
            Err(error) => {
                vault::wipe_dir(&dir);
                notifier.send(Event::OpenFailed { name: entry.name, error });
            }
        }
    });
}

/// Dekripsi ke memori (pratinjau gambar).
pub fn decrypt_to_memory(key: &Key, store: &SharedStorage, blob: &str, max_size: u64) -> Result<Vec<u8>, String> {
    let meta = store.stat(&blob_rel(blob)).map_err(|e| e.to_string())?.ok_or("file belum tersinkron")?;
    if meta.size > max_size + 1024 {
        return Err("file terlalu besar untuk pratinjau".into());
    }
    let mut out = Vec::new();
    read_blob_to(store, key, blob, &mut out, &Progress::default()).map_err(|e| e.to_string())?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::{DeviceInfo, LocalCtx};
    use crate::storage::StdFs;
    use std::sync::mpsc;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("neunvault-jobs-{tag}-{}", vault::new_id()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn wait_import(rx: &mpsc::Receiver<Event>, v: &mut Vault) -> (usize, Vec<String>) {
        loop {
            match rx.recv_timeout(std::time::Duration::from_secs(30)).expect("timeout") {
                Event::FileImported { entry } => v.insert_file(entry),
                Event::ImportFinished { ok, failed, .. } => return (ok, failed),
                _ => {}
            }
        }
    }

    #[test]
    fn import_export_open_roundtrip_through_storage() {
        let (shared, local_root, src, out) = (tmpdir("s"), tmpdir("l"), tmpdir("src"), tmpdir("out"));
        let local = LocalCtx { root: local_root.clone(), device: DeviceInfo { id: "aaaa0001".into(), name: "Laptop".into() } };
        let store: SharedStorage = StdFs::new(&shared);
        let mut v = Vault::create_with(store.clone(), &local, "kata sandi kuat 123", crate::crypto::KdfParams { m_kib: 64, t: 1, p: 1 }).unwrap();

        // sumber: file besar (> 1 chunk), file kosong, folder bersarang, nama bentrok
        fs::create_dir_all(src.join("proyek/dalam")).unwrap();
        let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        fs::write(src.join("proyek/besar.bin"), &big).unwrap();
        fs::write(src.join("proyek/dalam/kosong.txt"), b"").unwrap();
        fs::write(src.join("proyek/dalam/catatan.txt"), b"halo").unwrap();
        fs::write(src.join("catatan.txt"), b"root").unwrap();

        let (tx, rx) = mpsc::channel();
        let n = Notifier { tx, ctx: eframe::egui::Context::default() };
        for round in 0..2 {
            let plan = plan_import(&mut v, &[src.join("proyek"), src.join("catatan.txt")], None);
            assert_eq!(plan.items.len(), 4);
            let progress = Arc::new(Progress::default());
            progress.total.store(plan.total.max(1), Ordering::Relaxed);
            spawn_import(n.clone(), 1, v.file_key(), v.store(), plan.items, progress.clone(), plan.skipped);
            let (ok, failed) = wait_import(&rx, &mut v);
            assert_eq!((ok, failed.len()), (4, 0), "{failed:?}");
            assert!(progress.fraction() > 0.99);
            if round == 1 {
                assert!(v.children(None).iter().any(|e| e.name == "proyek (2)"), "nama bentrok diberi sufiks");
            }
        }
        v.save().unwrap();

        // ekspor ke folder lokal lewat Storage
        let ids: Vec<String> = v.children(None).iter().filter(|e| e.name == "proyek").map(|e| e.id.clone()).collect();
        let dest: SharedStorage = StdFs::new(&out);
        let plan = plan_export(&v, &ids, &dest);
        spawn_export(n.clone(), 2, v.file_key(), v.store(), plan, dest, Arc::new(Progress::default()));
        loop {
            if let Event::ExportFinished { ok, failed, .. } = rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap() {
                assert_eq!((ok, failed.len()), (3, 0), "{failed:?}");
                break;
            }
        }
        assert_eq!(fs::read(out.join("proyek/besar.bin")).unwrap(), big);
        assert_eq!(fs::read(out.join("proyek/dalam/catatan.txt")).unwrap(), b"halo");
        assert!(out.join("proyek/dalam/kosong.txt").is_file());
        assert!(fs::read_dir(out.join("proyek")).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".nvpart")));

        // buka: hasil dekripsi hanya di folder LOKAL, bukan di folder brankas
        let f = v.entries().iter().find(|e| e.name == "besar.bin").unwrap().clone();
        spawn_open(n.clone(), v.file_key(), f, v.store(), v.tmp_dir());
        let path = loop {
            match rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap() {
                Event::Opened { path, .. } => break path,
                Event::OpenFailed { error, .. } => panic!("{error}"),
                _ => {}
            }
        };
        assert!(path.starts_with(&local_root) && !path.starts_with(&shared));
        assert_eq!(fs::read(&path).unwrap(), big);

        // dekripsi ke memori menolak blob yang bukan miliknya (AAD = id blob)
        let a = v.entries().iter().find(|e| e.name == "catatan.txt" && e.size == 4).unwrap().clone();
        let b = v.entries().iter().find(|e| e.name == "besar.bin").unwrap().clone();
        fs::copy(shared.join(blob_rel(&a.blob)), shared.join(blob_rel(&b.blob))).unwrap();
        assert!(decrypt_to_memory(&v.file_key(), &v.store(), &b.blob, 1 << 30).is_err());
        for d in [shared, local_root, src, out] {
            let _ = fs::remove_dir_all(d);
        }
    }
}
