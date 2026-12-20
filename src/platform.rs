//! Batas antara logika aplikasi dan sistem operasi: pemilih folder/file, membuka file, penyimpanan.
//! Desktop: dialog native lewat `rfd` (xdg-portal di Linux). Android: Storage Access Framework (lihat `android.rs`).
//!
//! Semua pemilih bersifat asinkron dari sisi aplikasi: hasilnya masuk antrean `PickEvent`
//! yang dibaca `App::tick`. Di desktop hasil langsung tersedia; di Android datang dari `onActivityResult`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::jobs::Source;
use crate::local::Location;
use crate::storage::{SharedStorage, StdFs};

pub struct PickedFile {
    pub name: String,
    pub size: u64,
    pub src: Source,
}

pub enum PickEvent {
    VaultFolder(Location),
    ExportFolder(Location),
    /// Desktop: file/folder lokal (dialog atau seret-lepas).
    Paths(Vec<PathBuf>),
    /// Android: dokumen hasil ACTION_OPEN_DOCUMENT.
    Documents(Vec<PickedFile>),
}

static QUEUE: Mutex<Vec<PickEvent>> = Mutex::new(Vec::new());

pub fn push(e: PickEvent) {
    if let Ok(mut q) = QUEUE.lock() {
        q.push(e);
    }
}

pub fn take_events() -> Vec<PickEvent> {
    QUEUE.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

pub const IS_ANDROID: bool = cfg!(target_os = "android");

/// Buka penyimpanan untuk lokasi yang diingat.
pub fn open_store(loc: &Location) -> Result<SharedStorage, String> {
    match loc {
        Location::Path { path } => {
            let p = PathBuf::from(path);
            if !p.is_dir() {
                return Err(format!("Folder brankas tidak ditemukan: {path}"));
            }
            Ok(StdFs::new(p))
        }
        Location::Saf { uri, .. } => {
            #[cfg(target_os = "android")]
            {
                crate::android::open_saf_store(uri)
            }
            #[cfg(not(target_os = "android"))]
            {
                let _ = uri;
                Err("Lokasi Android tidak tersedia di perangkat ini.".into())
            }
        }
    }
}

/// Folder lokal biasa sebagai tujuan ekspor (desktop) -> Storage.
pub fn store_for_location(loc: &Location) -> Result<SharedStorage, String> {
    open_store(loc)
}

#[cfg(not(target_os = "android"))]
mod imp {
    use super::*;

    pub fn pick_vault_folder() {
        if let Some(p) = rfd::FileDialog::new()
            .set_title("Pilih folder brankas (di dalam folder sinkronisasi)")
            .pick_folder()
        {
            push(PickEvent::VaultFolder(Location::Path { path: p.display().to_string() }));
        }
    }

    pub fn pick_export_folder() {
        if let Some(p) = rfd::FileDialog::new().set_title("Pilih folder tujuan ekspor").pick_folder() {
            push(PickEvent::ExportFolder(Location::Path { path: p.display().to_string() }));
        }
    }

    pub fn pick_files() {
        if let Some(p) = rfd::FileDialog::new().set_title("Pilih file untuk dienkripsi").pick_files() {
            push(PickEvent::Paths(p));
        }
    }

    pub fn pick_import_folder() {
        if let Some(p) = rfd::FileDialog::new().set_title("Pilih folder untuk dienkripsi").pick_folder() {
            push(PickEvent::Paths(vec![p]));
        }
    }

    pub fn open_file(path: &Path) -> Result<(), String> {
        open::that_detached(path).map_err(|e| e.to_string())
    }

    pub fn reveal_dir(path: &Path) {
        let _ = open::that_detached(path);
    }
}

#[cfg(target_os = "android")]
mod imp {
    use super::*;
    use crate::android;

    pub fn pick_vault_folder() {
        android::request_tree(android::REQ_VAULT_TREE);
    }
    pub fn pick_export_folder() {
        android::request_tree(android::REQ_EXPORT_TREE);
    }
    pub fn pick_files() {
        android::request_documents();
    }
    pub fn pick_import_folder() {
        // Android: impor folder dilakukan dengan memilih banyak dokumen sekaligus.
        android::request_documents();
    }
    pub fn open_file(path: &Path) -> Result<(), String> {
        android::view_file(path)
    }
    pub fn reveal_dir(_path: &Path) {}
}

pub use imp::*;
