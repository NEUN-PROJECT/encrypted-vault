//! Pemantau folder brankas (desktop): memberi tahu aplikasi saat layanan sinkron menulis file baru.
//! Android tidak memakainya; di sana muat ulang terjadi saat aplikasi dibuka kembali dan lewat tombol Segarkan.

use std::path::Path;

use crate::jobs::Notifier;

#[cfg(not(target_os = "android"))]
pub struct Watcher {
    _w: notify::RecommendedWatcher,
}

#[cfg(target_os = "android")]
pub struct Watcher;

#[cfg(not(target_os = "android"))]
pub fn start(root: &Path, notifier: Notifier) -> Option<Watcher> {
    use notify::{RecursiveMode, Watcher as _};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    let last = Arc::new(AtomicU64::new(0));
    let mut w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if res.is_err() {
            return;
        }
        // Batasi: paling banyak satu pemberitahuan per 300 ms.
        let now = crate::vault::now_ms();
        if now.saturating_sub(last.load(Ordering::Relaxed)) > 300 {
            last.store(now, Ordering::Relaxed);
            notifier.send(crate::jobs::Event::FolderChanged);
        }
    })
    .ok()?;
    let mut any = false;
    for sub in ["meta", "blobs"] {
        let p = root.join(sub);
        let _ = std::fs::create_dir_all(&p);
        any |= w.watch(&p, RecursiveMode::NonRecursive).is_ok();
    }
    any.then_some(Watcher { _w: w })
}

#[cfg(target_os = "android")]
pub fn start(_root: &Path, _notifier: Notifier) -> Option<Watcher> {
    None
}
