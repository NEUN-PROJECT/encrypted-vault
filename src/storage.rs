//! Abstraksi penyimpanan. Seluruh kode brankas (vault/sync/jobs) hanya bicara lewat trait
//! `Storage` dengan path relatif bergaya "blobs/abc.nvb" (pemisah selalu '/').
//!
//! Implementasi:
//! - `StdFs`   : std::fs di dalam satu folder akar (Windows, Linux, dan folder biasa di Android).
//! - `SafStorage` (hanya Android, lihat `android.rs`): Storage Access Framework lewat JNI.

use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileMeta {
    pub name: String,
    pub size: u64,
    /// Waktu modifikasi (ms sejak epoch); 0 bila tidak diketahui.
    pub modified_ms: u64,
    pub is_dir: bool,
}

pub trait Storage: Send + Sync {
    fn read(&self, rel: &str) -> io::Result<Vec<u8>>;
    /// Tulis seluruh isi file secara atomik (tulis ke file sementara lalu rename).
    fn write_atomic(&self, rel: &str, data: &[u8]) -> io::Result<()>;
    fn open_read(&self, rel: &str) -> io::Result<Box<dyn Read + Send>>;
    /// Buat/timpa file untuk ditulis berurutan. Panggil `finish` pada hasilnya bila sudah selesai.
    fn create(&self, rel: &str) -> io::Result<Box<dyn FinishWrite>>;
    fn rename(&self, from: &str, to: &str) -> io::Result<()>;
    fn remove(&self, rel: &str) -> io::Result<()>;
    /// Daftar isi satu folder (tidak rekursif). Folder yang belum ada = daftar kosong.
    fn list(&self, dir: &str) -> io::Result<Vec<FileMeta>>;
    fn stat(&self, rel: &str) -> io::Result<Option<FileMeta>>;
    fn create_dir_all(&self, rel: &str) -> io::Result<()>;
    /// Teks yang aman ditampilkan ke pengguna (mis. path atau nama folder).
    fn describe(&self) -> String;
}

/// Writer yang bisa "diselesaikan" (flush + fsync / tutup stream) dan melaporkan galat.
pub trait FinishWrite: Write + Send {
    fn finish(self: Box<Self>) -> io::Result<()>;
}

pub type SharedStorage = Arc<dyn Storage>;

pub fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg.to_string())
}

/// Tolak path relatif yang berbahaya (naik ke atas, absolut, dsb).
pub fn check_rel(rel: &str) -> io::Result<()> {
    if rel.is_empty() || rel.starts_with('/') || rel.contains('\\') || rel.contains('\0') {
        return Err(invalid("path relatif tidak valid"));
    }
    if rel.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
        return Err(invalid("path relatif tidak valid"));
    }
    Ok(())
}

// ------------------------------------------------------------------ std::fs
pub struct StdFs {
    root: PathBuf,
}

impl StdFs {
    pub fn new(root: impl Into<PathBuf>) -> Arc<StdFs> {
        Arc::new(StdFs { root: root.into() })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn full(&self, rel: &str) -> io::Result<PathBuf> {
        check_rel(rel)?;
        let mut p = self.root.clone();
        for part in rel.split('/') {
            p.push(part);
        }
        // Pertahanan berlapis: hasil akhir tidak boleh keluar dari akar.
        debug_assert!(p.components().all(|c| !matches!(c, Component::ParentDir)));
        Ok(p)
    }
}

struct FsWriter {
    f: std::io::BufWriter<std::fs::File>,
}

impl Write for FsWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.f.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.f.flush()
    }
}

impl FinishWrite for FsWriter {
    fn finish(mut self: Box<Self>) -> io::Result<()> {
        self.f.flush()?;
        self.f.get_ref().sync_all()
    }
}

fn meta_of(name: String, m: &std::fs::Metadata) -> FileMeta {
    let modified_ms = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    FileMeta { name, size: m.len(), modified_ms, is_dir: m.is_dir() }
}

impl Storage for StdFs {
    fn read(&self, rel: &str) -> io::Result<Vec<u8>> {
        std::fs::read(self.full(rel)?)
    }

    fn write_atomic(&self, rel: &str, data: &[u8]) -> io::Result<()> {
        let path = self.full(rel)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut tmp = path.clone().into_os_string();
        tmp.push(".wtmp");
        let tmp = PathBuf::from(tmp);
        {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(data)?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, &path)
    }

    fn open_read(&self, rel: &str) -> io::Result<Box<dyn Read + Send>> {
        Ok(Box::new(std::io::BufReader::with_capacity(256 * 1024, std::fs::File::open(self.full(rel)?)?)))
    }

    fn create(&self, rel: &str) -> io::Result<Box<dyn FinishWrite>> {
        let path = self.full(rel)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let f = std::fs::File::create(path)?;
        Ok(Box::new(FsWriter { f: std::io::BufWriter::with_capacity(256 * 1024, f) }))
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        std::fs::rename(self.full(from)?, self.full(to)?)
    }

    fn remove(&self, rel: &str) -> io::Result<()> {
        match std::fs::remove_file(self.full(rel)?) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }

    fn list(&self, dir: &str) -> io::Result<Vec<FileMeta>> {
        let path = if dir.is_empty() { self.root.clone() } else { self.full(dir)? };
        let rd = match std::fs::read_dir(&path) {
            Ok(r) => r,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e),
        };
        let mut out = vec![];
        for e in rd.flatten() {
            if let Ok(m) = e.metadata() {
                out.push(meta_of(e.file_name().to_string_lossy().to_string(), &m));
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    fn stat(&self, rel: &str) -> io::Result<Option<FileMeta>> {
        let p = self.full(rel)?;
        match std::fs::metadata(&p) {
            Ok(m) => Ok(Some(meta_of(
                p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                &m,
            ))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn create_dir_all(&self, rel: &str) -> io::Result<()> {
        if rel.is_empty() {
            return std::fs::create_dir_all(&self.root);
        }
        std::fs::create_dir_all(self.full(rel)?)
    }

    fn describe(&self) -> String {
        self.root.display().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rel_validation() {
        assert!(check_rel("blobs/a.nvb").is_ok());
        assert!(check_rel("../x").is_err());
        assert!(check_rel("/abs").is_err());
        assert!(check_rel("a//b").is_err());
        assert!(check_rel("a\\b").is_err());
        assert!(check_rel("").is_err());
    }

    #[test]
    fn stdfs_basic_ops() {
        let d = std::env::temp_dir().join(format!("nv-store-{}", uuid::Uuid::new_v4().simple()));
        let s = StdFs::new(&d);
        s.write_atomic("meta/a.bin", b"halo").unwrap();
        assert_eq!(s.read("meta/a.bin").unwrap(), b"halo");
        assert_eq!(s.list("meta").unwrap().len(), 1, "tidak boleh ada sisa file sementara");
        assert!(s.stat("meta/zzz").unwrap().is_none());
        assert!(s.list("tidak-ada").unwrap().is_empty());
        let mut w = s.create("blobs/x.part").unwrap();
        w.write_all(b"1234").unwrap();
        w.finish().unwrap();
        s.rename("blobs/x.part", "blobs/x.nvb").unwrap();
        assert_eq!(s.stat("blobs/x.nvb").unwrap().unwrap().size, 4);
        s.remove("blobs/x.nvb").unwrap();
        s.remove("blobs/x.nvb").unwrap(); // idempoten
        assert!(s.read("../luar").is_err());
        let _ = std::fs::remove_dir_all(d);
    }
}
