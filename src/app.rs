//! State aplikasi dan logika (tanpa kode menggambar UI).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::jobs::{self, Event, Notifier, Progress};
use crate::local::{Config, LocalCtx, Location};
use crate::network::{NetworkConfig, NetworkState, NetworkSync};
use crate::platform::{self, PickEvent};
use crate::storage::{SharedStorage, StdFs};
use crate::theme;
use crate::vault::{self, Entry, GcPolicy, SyncWarning, Vault, VaultError};

pub const APP_NAME: &str = "NEUN Vault";

// ------------------------------------------------------------------ setelan
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub auto_lock_minutes: u32,
    pub grid_view: bool,
    pub show_details: bool,
    pub network_enabled: bool,
    pub network_relay: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { auto_lock_minutes: 10, grid_view: false, show_details: true, network_enabled: true, network_relay: String::new() }
    }
}

impl Settings {
    /// Setelan disimpan di data LOKAL perangkat, bukan di folder brankas.
    pub fn load(path: &Path) -> Settings {
        fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self, path: &Path) {
        if let Some(d) = path.parent() {
            let _ = fs::create_dir_all(d);
        }
        if let Ok(j) = serde_json::to_vec_pretty(self) {
            let _ = fs::write(path, j);
        }
    }
}

// ------------------------------------------------------------------ tipe UI
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    /// Belum ada folder brankas yang dipilih.
    Choose,
    Setup,
    Locked,
    Unlocked,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Modified,
    Size,
    Kind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Ok,
    Error,
}

pub struct Toast {
    pub text: String,
    pub kind: ToastKind,
    pub born: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AfterLock {
    Lock,
    Quit,
}

pub enum Dialog {
    NewFolder { name: String, err: Option<String> },
    Rename { id: String, name: String, err: Option<String> },
    Delete { ids: Vec<String> },
    ChangePassword { old: String, new: String, confirm: String, err: Option<String> },
    Settings { minutes: u32 },
    About,
    Unsaved { then: AfterLock },
    Report { title: String, lines: Vec<String> },
    SyncInfo,
}

pub enum Action {
    Navigate(Option<String>),
    Back,
    Forward,
    Up,
    OpenEntry(String),
    AddFiles,
    AddFolder,
    NewFolder,
    Export(Vec<String>),
    Rename(String),
    Delete(Vec<String>),
    MoveTo(Vec<String>, Option<String>),
    Reveal(String),
    SelectAll,
    Lock,
    CancelJob(u64),
    Refresh,
}

pub struct JobInfo {
    pub id: u64,
    pub title: String,
    pub progress: Arc<Progress>,
}

pub struct OpenFile {
    pub id: String,
    pub name: String,
    pub path: PathBuf,
    pub mtime: Option<SystemTime>,
    pub size: u64,
}

pub struct Preview {
    pub id: String,
    pub tex: Option<egui::TextureHandle>,
    pub err: Option<String>,
}

pub struct App {
    pub ctx: egui::Context,
    pub local: LocalCtx,
    pub location: Option<Location>,
    pub store: Option<SharedStorage>,
    pub settings: Settings,
    pub screen: Screen,
    pub vault: Option<Vault>,

    // layar kunci
    pub pw: String,
    pub pw2: String,
    pub show_pw: bool,
    pub auth_err: Option<String>,
    pub failed_attempts: u32,
    pub locked_until: Option<Instant>,
    pub auth_rx: Option<Receiver<Result<Vault, VaultError>>>,
    pub auth_is_create: bool,

    // penjelajah
    pub cwd: Option<String>,
    pub back: Vec<Option<String>>,
    pub fwd: Vec<Option<String>>,
    pub selected: Vec<String>,
    pub anchor: Option<String>,
    pub search: String,
    pub sort: SortKey,
    pub sort_asc: bool,
    pub expanded: HashSet<String>,
    pub dragging: Option<Vec<String>>,
    pub drop_target: Option<Option<String>>,
    pub focus_search: bool,
    pub preview: Option<Preview>,

    // mode layar sempit (ponsel)
    pub compact: bool,
    pub select_mode: bool,
    pub show_search: bool,

    pub dialog: Option<Dialog>,
    pub toasts: Vec<Toast>,

    // pekerjaan latar
    pub tx: Sender<Event>,
    pub rx: Receiver<Event>,
    pub jobs: Vec<JobInfo>,
    pub next_job: u64,
    pub unsaved_imports: usize,
    pub open_files: Vec<OpenFile>,
    pub pending_export: Option<Vec<String>>,

    // sinkronisasi
    pub watcher: Option<crate::watch::Watcher>,
    pub need_refresh: Option<Instant>,
    pub was_focused: bool,

    // sinkronisasi jaringan
    pub network: Option<NetworkSync>,
    pub network_state: Option<Arc<NetworkState>>,

    pub last_activity: Instant,
    pub allow_close: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::setup(&cc.egui_ctx);
        #[cfg(target_os = "android")]
        crate::android::register_ctx(cc.egui_ctx.clone());
        let root = crate::local::default_root();
        let local = LocalCtx::load(&root);
        // Sisa file sementara dari sesi sebelumnya (mis. aplikasi crash) dibersihkan.
        vault::wipe_dir(&local.tmp_dir());
        let settings = Settings::load(&local.settings_path());
        let mut cfg = Config::load(&root);
        // Kompatibilitas: brankas versi lama berada langsung di folder data lokal.
        if cfg.location.is_none() && Vault::exists(StdFs::new(&root).as_ref()) {
            cfg.location = Some(Location::Path { path: root.display().to_string() });
            cfg.save(&root);
        } else if cfg.location.is_none() {
            // Pertama kali dijalankan: buat folder sinkron default secara otomatis
            // agar semua perangkat (Android, Linux, Desktop) bisa menunjuk ke folder yang sama.
            let sync_folder = crate::local::default_sync_folder();
            cfg.location = Some(Location::Path { path: sync_folder.display().to_string() });
            cfg.save(&root);
        }
        let (tx, rx) = mpsc::channel();
        let mut app = App {
            ctx: cc.egui_ctx.clone(),
            local,
            location: None,
            store: None,
            settings,
            screen: Screen::Choose,
            vault: None,
            pw: String::new(),
            pw2: String::new(),
            show_pw: false,
            auth_err: None,
            failed_attempts: 0,
            locked_until: None,
            auth_rx: None,
            auth_is_create: false,
            cwd: None,
            back: vec![],
            fwd: vec![],
            selected: vec![],
            anchor: None,
            search: String::new(),
            sort: SortKey::Name,
            sort_asc: true,
            expanded: HashSet::new(),
            dragging: None,
            drop_target: None,
            focus_search: false,
            preview: None,
            compact: false,
            select_mode: false,
            show_search: false,
            dialog: None,
            toasts: vec![],
            tx,
            rx,
            jobs: vec![],
            next_job: 1,
            unsaved_imports: 0,
            open_files: vec![],
            pending_export: None,
            watcher: None,
            need_refresh: None,
            was_focused: true,
            network: None,
            network_state: None,
            last_activity: Instant::now(),
            allow_close: false,
        };
        app.apply_location(cfg.location);
        app
    }

    pub fn toast(&mut self, kind: ToastKind, text: impl Into<String>) {
        self.toasts.push(Toast { text: text.into(), kind, born: Instant::now() });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    pub fn notifier(&self) -> Notifier {
        Notifier { tx: self.tx.clone(), ctx: self.ctx.clone() }
    }

    // ------------------------------------------------------- lokasi brankas
    pub fn location_label(&self) -> String {
        self.location.as_ref().map(|l| l.label()).unwrap_or_else(|| "(belum dipilih)".into())
    }

    /// Simpan pilihan lokasi (di config lokal, di luar folder brankas) lalu terapkan.
    pub fn set_location(&mut self, loc: Option<Location>) {
        let mut cfg = Config::load(&self.local.root);
        cfg.location = loc.clone();
        cfg.save(&self.local.root);
        self.apply_location(loc);
    }

    fn apply_location(&mut self, loc: Option<Location>) {
        self.watcher = None;
        self.store = None;
        self.pw.clear();
        self.pw2.clear();
        self.auth_err = None;
        self.location = loc.clone();
        let Some(l) = loc else {
            self.screen = Screen::Choose;
            return;
        };
        match platform::open_store(&l) {
            Ok(store) => {
                self.screen = if Vault::exists(store.as_ref()) { Screen::Locked } else { Screen::Setup };
                if let Location::Path { path } = &l {
                    self.watcher = crate::watch::start(Path::new(path), self.notifier());
                }
                self.store = Some(store);
            }
            Err(e) => {
                self.screen = Screen::Choose;
                self.auth_err = Some(e);
            }
        }
    }

    pub fn choose_folder(&mut self) {
        platform::pick_vault_folder();
    }

    // ------------------------------------------------------- autentikasi
    pub fn submit_auth(&mut self) {
        if self.auth_rx.is_some() {
            return;
        }
        if let Some(t) = self.locked_until {
            if Instant::now() < t {
                return;
            }
        }
        let Some(store) = self.store.clone() else { return };
        let create = self.screen == Screen::Setup;
        if create {
            if self.pw != self.pw2 {
                self.auth_err = Some("Konfirmasi password tidak sama.".into());
                return;
            }
            if self.pw.chars().count() < vault::MIN_PASSWORD_LEN {
                self.auth_err = Some(VaultError::WeakPassword.to_string());
                return;
            }
        } else if self.pw.is_empty() {
            self.auth_err = Some("Masukkan password.".into());
            return;
        }
        self.auth_err = None;
        self.auth_is_create = create;
        let local = self.local.clone();
        let mut password = std::mem::take(&mut self.pw);
        let (tx, rx) = mpsc::channel();
        self.auth_rx = Some(rx);
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let res = if create { Vault::create(store, &local, &password) } else { Vault::unlock(store, &local, &password) };
            zeroize::Zeroize::zeroize(&mut password);
            let _ = tx.send(res);
            ctx.request_repaint();
        });
    }

    fn poll_auth(&mut self) {
        let Some(rx) = &self.auth_rx else { return };
        let Ok(res) = rx.try_recv() else { return };
        self.auth_rx = None;
        zeroize::Zeroize::zeroize(&mut self.pw2);
        self.pw2.clear();
        match res {
            Ok(v) => {
                let migrated = v.migrated;
                let warn = v.warnings.len();
                let kdf_ms = v.kdf_ms;
                self.vault = Some(v);
                self.screen = Screen::Unlocked;
                self.failed_attempts = 0;
                self.locked_until = None;
                self.last_activity = Instant::now();
                self.cwd = None;
                self.back.clear();
                self.fwd.clear();
                self.selected.clear();
                self.select_mode = false;

                // Mulai sinkronisasi jaringan saat brankas dibuka.
                if let Some(_vault) = &self.vault {
                    let vault_root = self.location.as_ref().and_then(|loc| match loc {
                        crate::local::Location::Path { path } => Some(PathBuf::from(path.clone())),
                        _ => None,
                    }).unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
                    let device_id = self.local.device.id.clone();
                    let device_name = self.local.device.name.clone();
                    let relay = self.settings.network_relay.clone();
                    let enabled = self.settings.network_enabled;

                    let config = NetworkConfig {
                        relay_addr: if relay.is_empty() { "relay.neun-vault.io:42424".to_string() } else { relay },
                        device_id,
                        device_name,
                        enabled,
                        vault_root,
                    };
                    let state = Arc::new(NetworkState::new(config));
                    let mut net = NetworkSync::new();
                    net.start(state.clone());
                    self.network_state = Some(state.clone());
                    self.network = Some(net);
                }

                self.toast(
                    ToastKind::Ok,
                    if self.auth_is_create { "Brankas dibuat. Semua file kini terenkripsi." } else { "Brankas terbuka." },
                );
                if migrated {
                    self.toast(ToastKind::Info, "Brankas dimigrasi ke format sinkronisasi baru. Cadangan ada di folder \"legacy\".");
                }
                if warn > 0 {
                    self.toast(ToastKind::Info, "Ada catatan sinkronisasi. Ketuk indikator di bilah status untuk detail.");
                }
                if kdf_ms > 4000 {
                    self.toast(ToastKind::Info, format!("Penurunan kunci memakan {:.1} detik di perangkat ini.", kdf_ms as f64 / 1000.0));
                }
            }
            Err(VaultError::WrongPassword) => {
                self.failed_attempts += 1;
                let wait = (1u64 << self.failed_attempts.min(5)).min(30);
                self.locked_until = Some(Instant::now() + Duration::from_secs(wait));
                self.auth_err = Some(format!("Password salah. Coba lagi dalam {wait} detik."));
            }
            Err(e) => self.auth_err = Some(e.to_string()),
        }
    }

    // ----------------------------------------------------- sinkronisasi
    pub fn refresh_vault(&mut self, manual: bool) {
        if !self.jobs.is_empty() {
            if manual {
                self.toast(ToastKind::Info, "Tunggu proses yang berjalan selesai dulu.");
            }
            return;
        }
        let Some(v) = self.vault.as_mut() else { return };
        let res = v.refresh();
        if res.is_ok() {
            let _ = v.gc(&GcPolicy::default());
        }
        match res {
            Ok(true) => {
                self.ensure_cwd_valid();
                if let Some(v) = &self.vault {
                    self.selected.retain(|id| v.get(id).is_some());
                }
                self.preview = None;
                self.toast(ToastKind::Info, "Perubahan dari perangkat lain dimuat.");
            }
            Ok(false) => {
                if manual {
                    self.toast(ToastKind::Ok, "Sudah yang terbaru.");
                }
            }
            Err(e) => self.toast(ToastKind::Error, format!("Gagal menyegarkan: {e}")),
        }
    }

    pub fn warnings(&self) -> Vec<SyncWarning> {
        self.vault.as_ref().map(|v| v.warnings.clone()).unwrap_or_default()
    }

    fn poll_picks(&mut self) {
        for ev in platform::take_events() {
            match ev {
                PickEvent::VaultFolder(loc) => self.set_location(Some(loc)),
                PickEvent::ExportFolder(loc) => {
                    if let Some(ids) = self.pending_export.take() {
                        self.export_to(ids, loc);
                    }
                }
                PickEvent::Paths(p) => {
                    if self.screen == Screen::Unlocked {
                        self.import_paths(p);
                    }
                }
                PickEvent::Documents(files) => {
                    if self.screen == Screen::Unlocked {
                        self.import_documents(files);
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------ kunci
    pub fn request_lock(&mut self, then: AfterLock) {
        if !self.changed_open_files().is_empty() {
            self.dialog = Some(Dialog::Unsaved { then });
            return;
        }
        self.finish_lock(then);
    }

    pub fn finish_lock(&mut self, then: AfterLock) {
        // Hentikan sinkronisasi jaringan saat brankas dikunci.
        if let Some(mut net) = self.network.take() {
            net.stop();
        }
        self.network_state = None;

        if let Some(v) = self.vault.as_mut() {
            let _ = v.save();
        }
        for j in &self.jobs {
            j.progress.cancel.store(true, Ordering::Relaxed);
        }
        if let Some(v) = &self.vault {
            vault::wipe_dir(&v.tmp_dir());
        }
        self.open_files.clear();
        self.vault = None; // Key di-zeroize saat di-drop
        self.preview = None;
        self.selected.clear();
        self.dragging = None;
        self.dialog = None;
        self.search.clear();
        self.jobs.clear();
        self.unsaved_imports = 0;
        self.pw.clear();
        self.pw2.clear();
        self.select_mode = false;
        self.pending_export = None;
        self.screen = Screen::Locked;
        if then == AfterLock::Quit {
            self.allow_close = true;
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    pub fn save_index(&mut self) {
        let res = self.vault.as_mut().map(|v| v.save());
        if let Some(Err(e)) = res {
            self.toast(ToastKind::Error, format!("Gagal menyimpan indeks: {e}"));
        } else {
            self.unsaved_imports = 0;
        }
    }

    // ------------------------------------------------- file yang dibuka
    pub fn changed_open_files(&self) -> Vec<usize> {
        self.open_files
            .iter()
            .enumerate()
            .filter(|(_, f)| match fs::metadata(&f.path) {
                Ok(m) => m.len() != f.size || m.modified().ok() != f.mtime,
                Err(_) => false,
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// Enkripsi ulang file sementara yang diubah sebagai blob BARU (blob lama dibuang GC kemudian).
    pub fn save_open_changes(&mut self) -> usize {
        let idxs = self.changed_open_files();
        let mut saved: Vec<(usize, Option<SystemTime>, u64)> = vec![];
        let mut errors = vec![];
        if let Some(v) = self.vault.as_mut() {
            let key = v.file_key();
            let store = v.store();
            for i in idxs {
                let f = &self.open_files[i];
                if v.get(&f.id).is_none() {
                    continue;
                }
                let blob = vault::new_id();
                match jobs::write_blob_from_path(&store, &key, &blob, &f.path) {
                    Ok(size) => match v.replace_content(&f.id, &blob, size) {
                        Ok(()) => {
                            let m = fs::metadata(&f.path).ok();
                            saved.push((i, m.as_ref().and_then(|m| m.modified().ok()), m.map(|m| m.len()).unwrap_or(0)));
                        }
                        Err(e) => errors.push(format!("{} ({e})", f.name)),
                    },
                    Err(e) => errors.push(format!("{} ({e})", f.name)),
                }
            }
            if !saved.is_empty() {
                if let Err(e) = v.save() {
                    errors.push(format!("log perubahan ({e})"));
                }
            }
        }
        for (i, mtime, size) in &saved {
            self.open_files[*i].mtime = *mtime;
            self.open_files[*i].size = *size;
        }
        if !errors.is_empty() {
            self.dialog = Some(Dialog::Report { title: "Gagal menyimpan perubahan".into(), lines: errors });
        }
        if !saved.is_empty() {
            self.preview = None;
        }
        saved.len()
    }

    // --------------------------------------------------------- navigasi
    pub fn navigate(&mut self, target: Option<String>) {
        if self.cwd != target {
            self.back.push(self.cwd.clone());
            self.fwd.clear();
            self.cwd = target;
        }
        self.search.clear();
        self.selected.clear();
        self.anchor = None;
        self.expand_path_to_cwd();
    }

    fn expand_path_to_cwd(&mut self) {
        if let Some(v) = &self.vault {
            for e in v.breadcrumb(self.cwd.as_deref()) {
                self.expanded.insert(e.id.clone());
            }
        }
    }

    fn ensure_cwd_valid(&mut self) {
        if let (Some(v), Some(c)) = (&self.vault, &self.cwd) {
            if v.get(c).is_none() {
                self.cwd = None;
            }
        }
        self.back.retain(|b| match (&self.vault, b) {
            (Some(v), Some(id)) => v.get(id).is_some(),
            _ => true,
        });
        self.fwd.retain(|b| match (&self.vault, b) {
            (Some(v), Some(id)) => v.get(id).is_some(),
            _ => true,
        });
    }

    pub fn selected_entries(&self) -> Vec<Entry> {
        let Some(v) = &self.vault else { return vec![] };
        self.selected.iter().filter_map(|id| v.get(id).cloned()).collect()
    }

    // ----------------------------------------------------------- aksi
    pub fn apply(&mut self, a: Action) {
        match a {
            Action::Navigate(t) => self.navigate(t),
            Action::Back => {
                if let Some(p) = self.back.pop() {
                    self.fwd.push(self.cwd.clone());
                    self.cwd = p;
                    self.search.clear();
                    self.selected.clear();
                    self.expand_path_to_cwd();
                }
            }
            Action::Forward => {
                if let Some(p) = self.fwd.pop() {
                    self.back.push(self.cwd.clone());
                    self.cwd = p;
                    self.search.clear();
                    self.selected.clear();
                    self.expand_path_to_cwd();
                }
            }
            Action::Up => {
                let parent = self
                    .vault
                    .as_ref()
                    .and_then(|v| self.cwd.as_deref().and_then(|c| v.get(c)))
                    .and_then(|e| e.parent.clone());
                if self.cwd.is_some() {
                    self.navigate(parent);
                }
            }
            Action::OpenEntry(id) => self.open_entry(&id),
            Action::AddFiles => platform::pick_files(),
            Action::AddFolder => platform::pick_import_folder(),
            Action::Refresh => self.refresh_vault(true),
            Action::NewFolder => self.dialog = Some(Dialog::NewFolder { name: "Folder baru".into(), err: None }),
            Action::Export(ids) => self.export(ids),
            Action::Rename(id) => {
                if let Some(e) = self.vault.as_ref().and_then(|v| v.get(&id)) {
                    self.dialog = Some(Dialog::Rename { id, name: e.name.clone(), err: None });
                }
            }
            Action::Delete(ids) => {
                if !ids.is_empty() {
                    self.dialog = Some(Dialog::Delete { ids });
                }
            }
            Action::MoveTo(ids, target) => self.move_to(ids, target),
            Action::Reveal(id) => {
                let parent = self.vault.as_ref().and_then(|v| v.get(&id)).map(|e| e.parent.clone());
                if let Some(p) = parent {
                    self.navigate(p);
                    self.selected = vec![id.clone()];
                    self.anchor = Some(id);
                }
            }
            Action::SelectAll => {
                let ids: Vec<String> = self.visible_entries().into_iter().map(|e| e.id).collect();
                self.selected = ids;
            }
            Action::Lock => self.request_lock(AfterLock::Lock),
            Action::CancelJob(id) => {
                if let Some(j) = self.jobs.iter().find(|j| j.id == id) {
                    j.progress.cancel.store(true, Ordering::Relaxed);
                }
            }
        }
    }

    fn open_entry(&mut self, id: &str) {
        let Some(v) = &self.vault else { return };
        let Some(e) = v.get(id).cloned() else { return };
        if e.is_folder() {
            self.navigate(Some(e.id));
            return;
        }
        // Sudah pernah dibuka di sesi ini? Buka ulang file sementaranya.
        if let Some(f) = self.open_files.iter().find(|f| f.id == e.id && f.path.exists()) {
            let _ = platform::open_file(&f.path);
            return;
        }
        jobs::spawn_open(self.notifier(), v.file_key(), e.clone(), v.store(), v.tmp_dir());
        self.toast(ToastKind::Info, format!("Mendekripsi \"{}\"…", e.name));
    }

    pub fn import_paths(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let cwd = self.cwd.clone();
        let Some(v) = self.vault.as_mut() else { return };
        let plan = jobs::plan_import(v, &paths, cwd.as_deref());
        let key = v.file_key();
        let store = v.store();
        if plan.folders_created > 0 {
            let _ = v.save();
        }
        if plan.items.is_empty() {
            if plan.skipped.is_empty() {
                if plan.folders_created > 0 {
                    self.toast(ToastKind::Ok, "Folder kosong ditambahkan.");
                }
            } else {
                self.dialog = Some(Dialog::Report { title: "Tidak ada file yang bisa ditambahkan".into(), lines: plan.skipped });
            }
            return;
        }
        let job = self.next_job;
        self.next_job += 1;
        let progress = Arc::new(Progress::default());
        progress.total.store(plan.total.max(1), Ordering::Relaxed);
        self.jobs.push(JobInfo {
            id: job,
            title: format!("Mengenkripsi {} file", plan.items.len()),
            progress: progress.clone(),
        });
        jobs::spawn_import(self.notifier(), job, key, store, plan.items, progress, plan.skipped);
    }

    /// Android: dokumen hasil pemilih (content://) diimpor lewat stream.
    pub fn import_documents(&mut self, files: Vec<platform::PickedFile>) {
        if files.is_empty() {
            return;
        }
        let cwd = self.cwd.clone();
        let Some(v) = self.vault.as_ref() else { return };
        let list = files.into_iter().map(|f| (f.name, f.size, f.src)).collect();
        let plan = jobs::plan_import_sources(v, list, cwd.as_deref());
        let (key, store) = (v.file_key(), v.store());
        let job = self.next_job;
        self.next_job += 1;
        let progress = Arc::new(Progress::default());
        progress.total.store(plan.total.max(1), Ordering::Relaxed);
        self.jobs.push(JobInfo { id: job, title: format!("Mengenkripsi {} file", plan.items.len()), progress: progress.clone() });
        jobs::spawn_import(self.notifier(), job, key, store, plan.items, progress, plan.skipped);
    }

    fn export(&mut self, ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        self.pending_export = Some(ids);
        platform::pick_export_folder();
    }

    fn export_to(&mut self, ids: Vec<String>, loc: Location) {
        let dest = match platform::store_for_location(&loc) {
            Ok(d) => d,
            Err(e) => {
                self.toast(ToastKind::Error, e);
                return;
            }
        };
        let Some(v) = self.vault.as_ref() else { return };
        let plan = jobs::plan_export(v, &ids, &dest);
        let (key, store) = (v.file_key(), v.store());
        let job = self.next_job;
        self.next_job += 1;
        let progress = Arc::new(Progress::default());
        progress.total.store(plan.total.max(1), Ordering::Relaxed);
        self.jobs.push(JobInfo { id: job, title: format!("Mengekspor {} file", plan.items.len()), progress: progress.clone() });
        jobs::spawn_export(self.notifier(), job, key, store, plan, dest, progress);
    }

    fn move_to(&mut self, ids: Vec<String>, target: Option<String>) {
        let Some(v) = self.vault.as_mut() else { return };
        match v.move_entries(&ids, target.as_deref()) {
            Ok(0) => {}
            Ok(n) => {
                let _ = v.save();
                self.selected.clear();
                self.toast(ToastKind::Ok, format!("{n} item dipindahkan."));
            }
            Err(e) => self.toast(ToastKind::Error, e.to_string()),
        }
    }

    pub fn confirm_delete(&mut self, ids: Vec<String>) {
        let Some(v) = self.vault.as_mut() else { return };
        match v.delete(&ids) {
            Ok(_) => {
                let _ = v.save();
                self.selected.clear();
                self.preview = None;
                self.ensure_cwd_valid();
                self.toast(ToastKind::Ok, "Dihapus permanen dari brankas.");
            }
            Err(e) => self.toast(ToastKind::Error, e.to_string()),
        }
    }

    // --------------------------------------------------------- event
    fn poll_events(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                Event::FileImported { entry } => {
                    if let Some(v) = self.vault.as_mut() {
                        v.insert_file(entry);
                        self.unsaved_imports += 1;
                        if self.unsaved_imports >= 20 {
                            let _ = v.save();
                            self.unsaved_imports = 0;
                        }
                    }
                }
                Event::ImportFinished { job, ok, failed, cancelled } => {
                    self.jobs.retain(|j| j.id != job);
                    self.save_index();
                    let msg = if cancelled {
                        format!("Dibatalkan. {ok} file sempat dienkripsi.")
                    } else {
                        format!("{ok} file dienkripsi dan disimpan di brankas.")
                    };
                    self.toast(if failed.is_empty() { ToastKind::Ok } else { ToastKind::Info }, msg);
                    if !failed.is_empty() {
                        self.dialog = Some(Dialog::Report { title: "Beberapa item gagal ditambahkan".into(), lines: failed });
                    }
                }
                Event::FolderChanged => {
                    if self.screen == Screen::Unlocked {
                        self.need_refresh.get_or_insert_with(Instant::now);
                    }
                }
                Event::ExportFinished { job, ok, failed, cancelled, dest } => {
                    self.jobs.retain(|j| j.id != job);
                    let msg = if cancelled {
                        format!("Ekspor dibatalkan. {ok} file selesai.")
                    } else {
                        format!("{ok} file diekspor ke {dest}")
                    };
                    self.toast(if failed.is_empty() { ToastKind::Ok } else { ToastKind::Info }, msg);
                    if !failed.is_empty() {
                        self.dialog = Some(Dialog::Report { title: "Beberapa file gagal diekspor".into(), lines: failed });
                    }
                }
                Event::Opened { id, path } => {
                    if self.vault.is_none() {
                        // Terkunci selagi dekripsi berjalan: jangan biarkan plaintext tertinggal.
                        if let Some(dir) = path.parent() {
                            vault::wipe_dir(dir);
                        }
                        continue;
                    }
                    let name = self.vault.as_ref().and_then(|v| v.get(&id)).map(|e| e.name.clone()).unwrap_or_default();
                    let m = fs::metadata(&path).ok();
                    self.open_files.retain(|f| f.id != id);
                    self.open_files.push(OpenFile {
                        id,
                        name,
                        mtime: m.as_ref().and_then(|m| m.modified().ok()),
                        size: m.map(|m| m.len()).unwrap_or(0),
                        path: path.clone(),
                    });
                    if let Err(e) = platform::open_file(&path) {
                        self.toast(ToastKind::Error, format!("Tidak bisa membuka file: {e}"));
                    }
                }
                Event::OpenFailed { name, error } => {
                    self.toast(ToastKind::Error, format!("Gagal membuka \"{name}\": {error}"));
                }
            }
        }
    }

    fn handle_dropped_files(&mut self) {
        if self.screen != Screen::Unlocked {
            return;
        }
        let dropped: Vec<PathBuf> =
            self.ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !dropped.is_empty() {
            self.import_paths(dropped);
        }
    }

    fn check_autolock(&mut self) {
        if self.screen != Screen::Unlocked || self.settings.auto_lock_minutes == 0 {
            return;
        }
        let limit = Duration::from_secs(self.settings.auto_lock_minutes as u64 * 60);
        if self.jobs.is_empty() && self.dialog.is_none() && self.last_activity.elapsed() >= limit {
            // Kunci otomatis: perubahan pada file yang sedang dibuka disimpan dulu agar tidak hilang.
            self.save_open_changes();
            self.finish_lock(AfterLock::Lock);
            self.toast(ToastKind::Info, "Brankas dikunci otomatis karena tidak ada aktivitas.");
        }
        self.ctx.request_repaint_after(Duration::from_secs(1));
    }

    /// Dipanggil setiap frame sebelum menggambar UI.
    pub fn tick(&mut self) {
        let ctx = self.ctx.clone();
        if ctx.input(|i| {
            i.pointer.any_down() || i.pointer.velocity().length_sq() > 0.0 || !i.events.is_empty()
        }) {
            self.last_activity = Instant::now();
        }
        self.compact = crate::platform::IS_ANDROID || ctx.content_rect().width() < 720.0;
        #[cfg(target_os = "android")]
        if crate::android::take_lock_request() && self.screen == Screen::Unlocked {
            // Ke background: kunci dan hapus file sementara. Perubahan dari penampil luar tidak dipantau di Android.
            self.finish_lock(AfterLock::Lock);
        }
        self.poll_auth();
        self.poll_picks();
        self.poll_events();
        let focused = ctx.input(|i| i.focused);
        if focused && !self.was_focused && self.screen == Screen::Unlocked {
            self.refresh_vault(false); // kembali ke aplikasi: muat hasil sinkronisasi
        }
        self.was_focused = focused;
        if let Some(t) = self.need_refresh {
            if t.elapsed() >= Duration::from_millis(900) {
                self.need_refresh = None;
                self.refresh_vault(false);
            } else {
                ctx.request_repaint_after(Duration::from_millis(300));
            }
        }
        self.handle_dropped_files();
        self.check_autolock();
        self.toasts.retain(|t| t.born.elapsed() < Duration::from_secs(5));
        if !self.toasts.is_empty() || !self.jobs.is_empty() || self.auth_rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if let Some(t) = self.locked_until {
            if Instant::now() >= t {
                self.locked_until = None;
            } else {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
        // Permintaan menutup jendela.
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && self.screen == Screen::Unlocked {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !self.jobs.is_empty() {
                self.toast(ToastKind::Info, "Tunggu proses enkripsi/ekspor selesai atau batalkan dulu.");
            } else {
                self.request_lock(AfterLock::Quit);
            }
        }
    }

    pub fn on_exit(&mut self) {
        if let Some(v) = self.vault.as_mut() {
            let _ = v.save();
        }
        vault::wipe_dir(&self.local.tmp_dir());
    }
}
