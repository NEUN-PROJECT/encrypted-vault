//! Tipe data inti brankas yang dipakai bersama oleh vault, sinkronisasi, dan UI.

use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Kind {
    File,
    Folder,
}

/// Satu item (file/folder) pada tampilan hasil penggabungan semua log perangkat.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub parent: Option<String>,
    pub name: String,
    pub kind: Kind,
    pub size: u64,
    pub created: i64,
    pub modified: i64,
    /// ID blob isi saat ini (kosong untuk folder). Blob bersifat immutable.
    #[serde(default)]
    pub blob: String,
    /// Isi file belum selesai disinkronkan ke perangkat ini.
    #[serde(default)]
    pub pending: bool,
    /// Salinan konflik hasil dua perangkat yang mengubah isi file yang sama.
    #[serde(default)]
    pub conflict: bool,
}

impl Entry {
    pub fn is_folder(&self) -> bool {
        self.kind == Kind::Folder
    }

    pub fn extension(&self) -> String {
        if self.is_folder() {
            return String::new();
        }
        Path::new(&self.name)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    }
}

/// Pecah "laporan.final.pdf" menjadi ("laporan.final", ".pdf").
pub fn split_ext(name: &str) -> (String, String) {
    let p = Path::new(name);
    match (p.file_stem(), p.extension()) {
        (Some(s), Some(e)) => (s.to_string_lossy().to_string(), format!(".{}", e.to_string_lossy())),
        _ => (name.to_string(), String::new()),
    }
}
