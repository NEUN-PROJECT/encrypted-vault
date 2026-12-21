//! Jembatan Android: JNI ke kelas Java kecil `SafBridge`/`MainActivity` (Storage Access Framework,
//! FileProvider, pemilih dokumen). Seluruh logika vault tetap di Rust; Java hanya memanggil API sistem.
//!
//! Alur data blob/log memakai FILE DESCRIPTOR: Java membuka dokumen lewat ContentResolver lalu
//! `detachFd()`, Rust membungkusnya menjadi `std::fs::File`. Jadi tidak ada penyalinan lewat JNI.
//!
//! CATATAN: modul ini hanya dikompilasi untuk target Android dan belum bisa diuji di lingkungan
//! pengembangan tanpa perangkat/emulator; lihat README bagian "Uji manual Android".

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::fd::FromRawFd;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use android_activity::AndroidApp;
use jni::objects::{GlobalRef, JClass, JObject, JObjectArray, JString, JValue};
use jni::sys::{jint, jlong, jobjectArray};
use jni::{JNIEnv, JavaVM};

use crate::jobs::Source;
use crate::local::Location;
use crate::platform::{self, PickEvent, PickedFile};
use crate::storage::{check_rel, FileMeta, FinishWrite, SharedStorage, Storage};

pub const REQ_VAULT_TREE: i32 = 1;
pub const REQ_EXPORT_TREE: i32 = 2;
const BRIDGE: &str = "com/neun/vault/SafBridge";

static VM: OnceLock<JavaVM> = OnceLock::new();
static CLASS: OnceLock<GlobalRef> = OnceLock::new();
static CTX: Mutex<Option<eframe::egui::Context>> = Mutex::new(None);

// Pelacakan UI eksternal: 0 = tidak ada, 1 = pemilih dokumen/folder, 2 = penampil file.
static EXTERNAL: AtomicU8 = AtomicU8::new(0);
static DEFER_LOCK: AtomicBool = AtomicBool::new(false);
static LOCK_NOW: AtomicBool = AtomicBool::new(false);

pub fn register_ctx(ctx: eframe::egui::Context) {
    *CTX.lock().unwrap() = Some(ctx);
}

fn repaint() {
    if let Some(c) = CTX.lock().unwrap().as_ref() {
        c.request_repaint();
    }
}

/// Dibaca `App::tick`: true bila aplikasi harus dikunci karena sempat ke background.
pub fn take_lock_request() -> bool {
    LOCK_NOW.swap(false, Ordering::SeqCst)
}

fn err(m: impl ToString) -> io::Error {
    io::Error::other(m.to_string())
}

/// Dipanggil sekali dari `android_main`: simpan JavaVM, kelas bridge, dan tentukan folder lokal.
pub fn init(app: &AndroidApp) {
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr() as *mut _) }.expect("JavaVM");
    {
        let mut env = vm.attach_current_thread().expect("attach");
        let activity = unsafe { JObject::from_raw(app.activity_as_ptr() as *mut _) };
        let cls = env.find_class(BRIDGE).expect("kelas SafBridge tidak ditemukan");
        let g = env.new_global_ref(&cls).expect("global ref");
        let _ = CLASS.set(g);
        let _ = env.call_static_method(&cls, "init", "(Landroid/app/Activity;)V", &[JValue::Object(&activity)]);

        // Blokir screenshot dan pratinjau di daftar aplikasi terbaru (FLAG_SECURE).
        let win_cls = env.find_class("android/app/NativeActivity").expect("kelas NativeActivity");
        let get_window = env.get_method_id(&win_cls, "getWindow", "()Landroid/view/Window;").expect("metode getWindow");
        let window = env.call_method(&activity, get_window, &[]).expect("panggil getWindow").l().expect("objek Window");
        let w_cls = env.find_class("android/view/Window").expect("kelas Window");
        let set_flags = env.get_method_id(&w_cls, "setFlags", "(II)V").expect("metode setFlags");
        let _ = env.call_method(&window, set_flags, &[JValue::Int(1024), JValue::Int(1024)]); // FLAG_SECURE = 1024
        for (name, setter) in [("filesDir", 0), ("cacheDir", 1)] {
            if let Ok(v) = env.call_static_method(&cls, name, "()Ljava/lang/String;", &[]) {
                if let Ok(o) = v.l() {
                    let s: String = env.get_string(&JString::from(o)).map(|s| s.into()).unwrap_or_default();
                    if !s.is_empty() {
                        if setter == 0 {
                            crate::local::set_root(s.into());
                        } else {
                            crate::local::set_tmp_dir(Path::new(&s).join("neun-tmp"));
                        }
                    }
                }
            }
        }
    }
    let _ = VM.set(vm);
}

/// Jalankan panggilan JNI statis ke SafBridge dengan penanganan exception Java.
fn with_env<R>(f: impl FnOnce(&mut JNIEnv, &JClass) -> jni::errors::Result<R>) -> io::Result<R> {
    let vm = VM.get().ok_or_else(|| err("JNI belum diinisialisasi"))?;
    let mut env = vm.attach_current_thread().map_err(err)?;
    let g = CLASS.get().ok_or_else(|| err("kelas bridge belum ada"))?;
    let cls = unsafe { JClass::from_raw(g.as_obj().as_raw()) };
    let r = f(&mut env, &cls);
    if env.exception_check().unwrap_or(false) {
        let msg = env
            .exception_occurred()
            .ok()
            .and_then(|t| {
                let _ = env.exception_clear();
                env.call_method(&t, "toString", "()Ljava/lang/String;", &[]).ok()?.l().ok()
            })
            .and_then(|o| env.get_string(&JString::from(o)).ok().map(|s| String::from(s)))
            .unwrap_or_else(|| "exception Java".into());
        return Err(err(msg));
    }
    r.map_err(err)
}

fn jstr(env: &mut JNIEnv, s: &str) -> jni::errors::Result<JString<'static>> {
    // SAFETY: referensi lokal hidup selama frame JNI saat ini.
    env.new_string(s).map(|j| unsafe { JString::from_raw(j.into_raw()) })
}

fn opt_string(env: &mut JNIEnv, o: JObject) -> Option<String> {
    if o.is_null() {
        None
    } else {
        env.get_string(&JString::from(o)).ok().map(|s| s.into())
    }
}

// ------------------------------------------------------------------ pemilih
pub fn request_tree(req: i32) {
    EXTERNAL.store(1, Ordering::SeqCst);
    let _ = with_env(|env, cls| env.call_static_method(cls, "pickTree", "(I)V", &[JValue::Int(req)]).map(|_| ()));
}

pub fn request_documents() {
    EXTERNAL.store(1, Ordering::SeqCst);
    let _ = with_env(|env, cls| env.call_static_method(cls, "pickDocuments", "()V", &[]).map(|_| ()));
}

/// Buka file hasil dekripsi (di cache privat) lewat FileProvider + Intent.ACTION_VIEW (izin baca sementara).
pub fn view_file(path: &Path) -> Result<(), String> {
    EXTERNAL.store(2, Ordering::SeqCst);
    let p = path.display().to_string();
    let res = with_env(|env, cls| {
        let js = jstr(env, &p)?;
        let r = env.call_static_method(cls, "viewFile", "(Ljava/lang/String;)Ljava/lang/String;", &[JValue::Object(&js)])?;
        Ok(opt_string(env, r.l()?))
    });
    match res {
        Ok(None) => Ok(()),
        Ok(Some(e)) => {
            EXTERNAL.store(0, Ordering::SeqCst);
            Err(e)
        }
        Err(e) => {
            EXTERNAL.store(0, Ordering::SeqCst);
            Err(e.to_string())
        }
    }
}

// Callback dari Java (MainActivity.onActivityResult dan lifecycle). Nama fungsi = nama JNI.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_neun_vault_MainActivity_nativeOnTree<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    req: jint,
    uri: JString<'l>,
    label: JString<'l>,
) {
    let uri: String = env.get_string(&uri).map(|s| s.into()).unwrap_or_default();
    let label: String = env.get_string(&label).map(|s| s.into()).unwrap_or_default();
    if uri.is_empty() {
        return;
    }
    let loc = Location::Saf { uri, label };
    platform::push(if req == REQ_EXPORT_TREE { PickEvent::ExportFolder(loc) } else { PickEvent::VaultFolder(loc) });
    repaint();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_neun_vault_MainActivity_nativeOnDocuments<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    uris: JObjectArray<'l>,
    names: JObjectArray<'l>,
    sizes: jni::objects::JLongArray<'l>,
) {
    let n = env.get_array_length(&uris).unwrap_or(0);
    let mut sz = vec![0i64; n as usize];
    let _ = env.get_long_array_region(&sizes, 0, &mut sz);
    let mut files = vec![];
    for i in 0..n {
        let (Ok(u), Ok(nm)) = (env.get_object_array_element(&uris, i), env.get_object_array_element(&names, i)) else { continue };
        let uri: String = env.get_string(&JString::from(u)).map(|s| s.into()).unwrap_or_default();
        let name: String = env.get_string(&JString::from(nm)).map(|s| s.into()).unwrap_or_default();
        let size = sz[i as usize].max(0) as u64;
        let src = Source::Custom(Arc::new(move || -> io::Result<Box<dyn Read + Send>> {
            let fd = open_fd(&uri, "r")?;
            Ok(Box::new(BufReader::with_capacity(256 * 1024, fd)))
        }));
        files.push(PickedFile { name, size, src });
    }
    platform::push(PickEvent::Documents(files));
    repaint();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_neun_vault_MainActivity_nativeOnStop<'l>(_e: JNIEnv<'l>, _c: JClass<'l>) {
    match EXTERNAL.load(Ordering::SeqCst) {
        0 => LOCK_NOW.store(true, Ordering::SeqCst), // ke background tanpa alasan: kunci
        2 => DEFER_LOCK.store(true, Ordering::SeqCst), // penampil file: kunci setelah kembali
        _ => {}
    }
    repaint();
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_neun_vault_MainActivity_nativeOnResume<'l>(_e: JNIEnv<'l>, _c: JClass<'l>) {
    if DEFER_LOCK.swap(false, Ordering::SeqCst) {
        LOCK_NOW.store(true, Ordering::SeqCst);
    }
    EXTERNAL.store(0, Ordering::SeqCst);
    repaint();
}

// ------------------------------------------------------------------ SAF Storage
fn open_fd(doc: &str, mode: &str) -> io::Result<File> {
    let fd = with_env(|env, cls| {
        let (d, m) = (jstr(env, doc)?, jstr(env, mode)?);
        env.call_static_method(cls, "openFd", "(Ljava/lang/String;Ljava/lang/String;)I", &[JValue::Object(&d), JValue::Object(&m)])?.i()
    })?;
    if fd < 0 {
        return Err(io::Error::new(io::ErrorKind::NotFound, "dokumen tidak dapat dibuka"));
    }
    // SAFETY: fd baru hasil detachFd(); kepemilikan berpindah ke File.
    Ok(unsafe { File::from_raw_fd(fd) })
}

pub fn open_saf_store(tree_uri: &str) -> Result<SharedStorage, String> {
    let ok = with_env(|env, cls| {
        let t = jstr(env, tree_uri)?;
        env.call_static_method(cls, "hasPermission", "(Ljava/lang/String;)Z", &[JValue::Object(&t)])?.z()
    })
    .map_err(|e| e.to_string())?;
    if !ok {
        return Err("Izin ke folder brankas hilang. Pilih folder lagi.".into());
    }
    Ok(Arc::new(SafStorage { tree: tree_uri.to_string() }))
}

pub struct SafStorage {
    tree: String,
}

impl SafStorage {
    /// Cari dokumen untuk path relatif; `create`=buat bila belum ada (dan folder perantaranya).
    fn resolve(&self, rel: &str, create: bool, dir: bool) -> io::Result<Option<String>> {
        if !rel.is_empty() {
            check_rel(rel)?;
        }
        with_env(|env, cls| {
            let (t, r) = (jstr(env, &self.tree)?, jstr(env, rel)?);
            let o = env.call_static_method(
                cls,
                "resolve",
                "(Ljava/lang/String;Ljava/lang/String;ZZ)Ljava/lang/String;",
                &[JValue::Object(&t), JValue::Object(&r), JValue::Bool(create as u8), JValue::Bool(dir as u8)],
            )?;
            Ok(opt_string(env, o.l()?))
        })
    }

    fn need(&self, rel: &str) -> io::Result<String> {
        self.resolve(rel, false, false)?.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, rel.to_string()))
    }

    fn doc_call(&self, name: &str, doc: &str) -> io::Result<bool> {
        with_env(|env, cls| {
            let d = jstr(env, doc)?;
            env.call_static_method(cls, name, "(Ljava/lang/String;)Z", &[JValue::Object(&d)])?.z()
        })
    }
}

struct FdWriter {
    f: BufWriter<File>,
}
impl Write for FdWriter {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.f.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.f.flush()
    }
}
impl FinishWrite for FdWriter {
    fn finish(mut self: Box<Self>) -> io::Result<()> {
        self.f.flush()?;
        let _ = self.f.get_ref().sync_all(); // sebagian provider tidak mendukung fsync
        Ok(())
    }
}

fn leaf(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}
fn parent(rel: &str) -> &str {
    rel.rsplit_once('/').map(|x| x.0).unwrap_or("")
}

impl Storage for SafStorage {
    fn read(&self, rel: &str) -> io::Result<Vec<u8>> {
        // SAF tidak punya rename-menimpa yang atomik: bila penulisan terputus, salinan .wtmp yang utuh dipakai.
        let doc = match self.resolve(rel, false, false)? {
            Some(d) => d,
            None => self.resolve(&format!("{rel}.wtmp"), false, false)?.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, rel.to_string()))?,
        };
        let mut v = vec![];
        open_fd(&doc, "r")?.read_to_end(&mut v)?;
        Ok(v)
    }

    fn write_atomic(&self, rel: &str, data: &[u8]) -> io::Result<()> {
        let tmp = format!("{rel}.wtmp");
        let tdoc = self.resolve(&tmp, true, false)?.ok_or_else(|| err("gagal membuat file sementara"))?;
        {
            let mut f = open_fd(&tdoc, "wt")?;
            f.write_all(data)?;
            let _ = f.sync_all();
        }
        if let Some(old) = self.resolve(rel, false, false)? {
            self.doc_call("delete", &old)?;
        }
        let new_name = leaf(rel).to_string();
        let ok = with_env(|env, cls| {
            let (d, n) = (jstr(env, &tdoc)?, jstr(env, &new_name)?);
            Ok(env
                .call_static_method(cls, "rename", "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;", &[JValue::Object(&d), JValue::Object(&n)])?
                .l()
                .map(|o| !o.is_null())
                .unwrap_or(false))
        })?;
        if ok { Ok(()) } else { Err(err("gagal mengganti nama file sementara")) }
    }

    fn open_read(&self, rel: &str) -> io::Result<Box<dyn Read + Send>> {
        let doc = self.need(rel)?;
        Ok(Box::new(BufReader::with_capacity(256 * 1024, open_fd(&doc, "r")?)))
    }

    fn create(&self, rel: &str) -> io::Result<Box<dyn FinishWrite>> {
        let doc = self.resolve(rel, true, false)?.ok_or_else(|| err("gagal membuat file"))?;
        let f = open_fd(&doc, "wt")?;
        Ok(Box::new(FdWriter { f: BufWriter::with_capacity(256 * 1024, f) }))
    }

    fn rename(&self, from: &str, to: &str) -> io::Result<()> {
        if parent(from) != parent(to) {
            return Err(err("rename lintas folder tidak didukung di SAF"));
        }
        let doc = self.need(from)?;
        if let Some(old) = self.resolve(to, false, false)? {
            self.doc_call("delete", &old)?;
        }
        let n = leaf(to).to_string();
        let ok = with_env(|env, cls| {
            let (d, nm) = (jstr(env, &doc)?, jstr(env, &n)?);
            Ok(!env
                .call_static_method(cls, "rename", "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;", &[JValue::Object(&d), JValue::Object(&nm)])?
                .l()?
                .is_null())
        })?;
        if ok { Ok(()) } else { Err(err("rename gagal")) }
    }

    fn remove(&self, rel: &str) -> io::Result<()> {
        match self.resolve(rel, false, false)? {
            Some(d) => self.doc_call("delete", &d).map(|_| ()),
            None => Ok(()),
        }
    }

    fn list(&self, dir: &str) -> io::Result<Vec<FileMeta>> {
        let Some(d) = (if dir.is_empty() { self.resolve("", false, true)? } else { self.resolve(dir, false, true)? }) else {
            return Ok(vec![]);
        };
        let rows: Vec<String> = with_env(|env, cls| {
            let dd = jstr(env, &d)?;
            let arr = env.call_static_method(cls, "list", "(Ljava/lang/String;)[Ljava/lang/String;", &[JValue::Object(&dd)])?.l()?;
            if arr.is_null() {
                return Ok(vec![]);
            }
            let arr: JObjectArray = arr.into();
            let n = env.get_array_length(&arr)?;
            let mut out = vec![];
            for i in 0..n {
                let o = env.get_object_array_element(&arr, i)?;
                if let Some(s) = opt_string(env, o) {
                    out.push(s);
                }
            }
            Ok(out)
        })?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let p: Vec<&str> = r.split('\u{1}').collect();
                (p.len() == 4).then(|| FileMeta {
                    name: p[0].to_string(),
                    size: p[1].parse().unwrap_or(0),
                    modified_ms: p[2].parse().unwrap_or(0),
                    is_dir: p[3] == "1",
                })
            })
            .collect())
    }

    fn stat(&self, rel: &str) -> io::Result<Option<FileMeta>> {
        let Some(d) = self.resolve(rel, false, false)? else { return Ok(None) };
        let row = with_env(|env, cls| {
            let dd = jstr(env, &d)?;
            let o = env.call_static_method(cls, "stat", "(Ljava/lang/String;)Ljava/lang/String;", &[JValue::Object(&dd)])?.l()?;
            Ok(opt_string(env, o))
        })?;
        Ok(row.and_then(|r| {
            let p: Vec<&str> = r.split('\u{1}').collect();
            (p.len() == 4).then(|| FileMeta { name: p[0].into(), size: p[1].parse().unwrap_or(0), modified_ms: p[2].parse().unwrap_or(0), is_dir: p[3] == "1" })
        }))
    }

    fn create_dir_all(&self, rel: &str) -> io::Result<()> {
        if rel.is_empty() {
            return Ok(());
        }
        self.resolve(rel, true, true).map(|_| ())
    }

    fn describe(&self) -> String {
        "folder Android (SAF)".into()
    }
}

#[allow(dead_code)]
fn _unused(_: jobjectArray, _: jlong) {}
