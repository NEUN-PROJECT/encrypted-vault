//! Data LOKAL perangkat (tidak pernah masuk folder brankas yang disinkronkan):
//! ID perangkat, lokasi brankas yang diingat, setelan, folder sementara (plaintext hasil dekripsi),
//! dan penghitung versi terakhir yang pernah terlihat (deteksi rollback).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

static ROOT_OVERRIDE: OnceLock<PathBuf> = OnceLock::new();
static TMP_OVERRIDE: OnceLock<PathBuf> = OnceLock::new();

/// Android: folder sementara harus berada di cache privat aplikasi (dibagikan lewat FileProvider).
pub fn set_tmp_dir(p: PathBuf) {
    let _ = TMP_OVERRIDE.set(p);
}

/// Dipanggil sekali oleh Android (direktori files internal aplikasi).
pub fn set_root(p: PathBuf) {
    let _ = ROOT_OVERRIDE.set(p);
}

/// Akar data lokal. Urutan: `set_root` (Android) -> env `NEUN_VAULT_DIR` -> folder `NeunVaultData`
/// di samping .exe (portabel) -> data lokal pengguna.
pub fn default_root() -> PathBuf {
    if let Some(p) = ROOT_OVERRIDE.get() {
        return p.clone();
    }
    if let Ok(p) = std::env::var("NEUN_VAULT_DIR") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            let portable = d.join("NeunVaultData");
            if portable.is_dir() {
                return portable;
            }
        }
    }
    dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join("NeunVault")
}

/// Folder sinkron default yang dibuat otomatis saat pertama kali dijalankan.
/// Path: Dokumen/NeunVault Sync (Windows/Linux) atau files/NeunVault Sync (Android).
/// Pengguna kemudian mengarahkan layanan sinkron (Syncthing/Drive/OneDrive/Dropbox)
/// ke folder ini agar semua perangkat melihat vault yang sama.
pub fn default_sync_folder() -> PathBuf {
    let base = dirs::document_dir()
        .unwrap_or_else(|| dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")));
    let p = base.join("NeunVault Sync");
    let _ = fs::create_dir_all(&p);
    p
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct LocalCtx {
    pub root: PathBuf,
    pub device: DeviceInfo,
}

impl LocalCtx {
    pub fn load(root: &Path) -> LocalCtx {
        LocalCtx { root: root.to_path_buf(), device: load_device(root) }
    }
    /// Folder file hasil dekripsi sementara. TIDAK di dalam folder brankas.
    pub fn tmp_dir(&self) -> PathBuf {
        if let Some(p) = TMP_OVERRIDE.get() {
            return p.clone();
        }
        self.root.join("tmp")
    }
    pub fn settings_path(&self) -> PathBuf {
        self.root.join("settings.json")
    }
    fn state_path(&self, vault_id: &str) -> PathBuf {
        self.root.join("state").join(format!("{vault_id}.json"))
    }
}

fn default_device_name() -> String {
    if cfg!(target_os = "android") {
        return "Android".into();
    }
    for k in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(v) = std::env::var(k) {
            if !v.trim().is_empty() {
                return v.trim().to_string();
            }
        }
    }
    if let Ok(s) = fs::read_to_string("/etc/hostname") {
        if !s.trim().is_empty() {
            return s.trim().to_string();
        }
    }
    "Perangkat".into()
}

fn load_device(root: &Path) -> DeviceInfo {
    let path = root.join("device.json");
    if let Some(d) = fs::read(&path).ok().and_then(|b| serde_json::from_slice::<DeviceInfo>(&b).ok()) {
        if d.id.len() >= 8 && d.id.chars().all(|c| c.is_ascii_hexdigit()) {
            return d;
        }
    }
    let d = DeviceInfo { id: crate::crypto::hex_encode(&crate::crypto::random_array::<8>()), name: default_device_name() };
    let _ = fs::create_dir_all(root);
    let _ = fs::write(&path, serde_json::to_vec_pretty(&d).unwrap_or_default());
    d
}

// ------------------------------------------------------------------ lokasi brankas
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum Location {
    /// Folder biasa di sistem file (Windows/Linux, atau path langsung di Android).
    Path { path: String },
    /// Pohon dokumen Android (SAF) berikut nama tampilannya.
    Saf { uri: String, label: String },
}

impl Location {
    pub fn label(&self) -> String {
        match self {
            Location::Path { path } => path.clone(),
            Location::Saf { label, .. } => label.clone(),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub location: Option<Location>,
}

impl Config {
    fn path(root: &Path) -> PathBuf {
        root.join("config.json")
    }
    pub fn load(root: &Path) -> Config {
        fs::read(Self::path(root)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self, root: &Path) {
        let _ = fs::create_dir_all(root);
        if let Ok(j) = serde_json::to_vec_pretty(self) {
            let _ = fs::write(Self::path(root), j);
        }
    }
}

// ------------------------------------------------------------------ deteksi rollback
/// Nomor urut tertinggi per perangkat yang pernah terlihat di brankas ini.
#[derive(Default, Serialize, Deserialize, Clone, Debug)]
pub struct Seen(pub BTreeMap<String, u64>);

impl Seen {
    pub fn load(ctx: &LocalCtx, vault_id: &str) -> Seen {
        fs::read(ctx.state_path(vault_id)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self, ctx: &LocalCtx, vault_id: &str) {
        let p = ctx.state_path(vault_id);
        if let Some(d) = p.parent() {
            let _ = fs::create_dir_all(d);
        }
        if let Ok(j) = serde_json::to_vec(self) {
            let _ = fs::write(p, j);
        }
    }
    pub fn get(&self, dev: &str) -> u64 {
        self.0.get(dev).copied().unwrap_or(0)
    }
    /// True bila ada perubahan.
    pub fn raise(&mut self, dev: &str, seq: u64) -> bool {
        let e = self.0.entry(dev.to_string()).or_insert(0);
        if seq > *e {
            *e = seq;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_is_stable_and_config_roundtrips() {
        let d = std::env::temp_dir().join(format!("nv-local-{}", uuid::Uuid::new_v4().simple()));
        let a = LocalCtx::load(&d);
        let b = LocalCtx::load(&d);
        assert_eq!(a.device.id, b.device.id);
        assert!(a.tmp_dir().starts_with(&d));
        let mut c = Config::default();
        c.location = Some(Location::Saf { uri: "content://x".into(), label: "Sync".into() });
        c.save(&d);
        assert_eq!(Config::load(&d).location, c.location);
        let mut s = Seen::default();
        assert!(s.raise("x", 5));
        assert!(!s.raise("x", 3));
        s.save(&a, "v1");
        assert_eq!(Seen::load(&a, "v1").get("x"), 5);
        let _ = fs::remove_dir_all(d);
    }
}
