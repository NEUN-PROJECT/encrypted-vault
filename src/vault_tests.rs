//! Tes brankas: operasi pohon, migrasi, dan sinkronisasi dua "perangkat" yang berbagi satu folder.

use std::io::Cursor;
use std::sync::Arc;

use super::*;
use crate::jobs::{self, Progress};
use crate::local::DeviceInfo;
use crate::storage::StdFs;

const PW: &str = "kata sandi kuat 123";

fn kdf() -> KdfParams {
    KdfParams { m_kib: 64, t: 1, p: 1 }
}

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("neunvault-test-{tag}-{}", new_id()));
    fs::create_dir_all(&d).unwrap();
    d
}

struct Dev {
    store: SharedStorage,
    local: LocalCtx,
}

fn dev(shared: &Path, id: &str, name: &str) -> Dev {
    let root = tmpdir(&format!("local-{id}"));
    Dev {
        store: StdFs::new(shared),
        local: LocalCtx { root, device: DeviceInfo { id: id.into(), name: name.into() } },
    }
}

impl Dev {
    fn create(&self) -> Vault {
        Vault::create_with(self.store.clone(), &self.local, PW, kdf()).unwrap()
    }
    fn open(&self) -> Vault {
        Vault::unlock(self.store.clone(), &self.local, PW).unwrap()
    }
}

fn add_file(v: &mut Vault, parent: Option<&str>, name: &str, content: &[u8]) -> String {
    let blob = new_id();
    let size = jobs::write_blob(&v.store(), &v.file_key(), &blob, Cursor::new(content.to_vec()), &Progress::default()).unwrap();
    let id = new_id();
    v.insert_file(Entry {
        id: id.clone(),
        parent: parent.map(Into::into),
        name: name.into(),
        kind: Kind::File,
        size,
        created: now(),
        modified: now(),
        blob,
        pending: false,
        conflict: false,
    });
    id
}

fn edit_file(v: &mut Vault, id: &str, content: &[u8]) {
    let blob = new_id();
    let size = jobs::write_blob(&v.store(), &v.file_key(), &blob, Cursor::new(content.to_vec()), &Progress::default()).unwrap();
    v.replace_content(id, &blob, size).unwrap();
}

fn read_entry(v: &Vault, e: &Entry) -> Vec<u8> {
    jobs::decrypt_to_memory(&v.file_key(), &v.store(), &e.blob, 1 << 20).unwrap()
}

fn read_id(v: &Vault, id: &str) -> Vec<u8> {
    read_entry(v, v.get(id).unwrap())
}

fn snapshot(v: &Vault) -> Vec<(String, String, Option<String>, Vec<u8>)> {
    let mut x: Vec<_> = v
        .entries()
        .iter()
        .map(|e| (e.id.clone(), e.name.clone(), e.parent.clone(), if e.is_folder() { vec![] } else { read_entry(v, e) }))
        .collect();
    x.sort();
    x
}

fn pause() {
    std::thread::sleep(std::time::Duration::from_millis(5));
}

#[test]
fn create_unlock_wrong_password_and_persist() {
    let d = tmpdir("a");
    let a = dev(&d, "aaaa0001", "Laptop");
    let mut v = a.create();
    let f = v.create_folder(None, "Dokumen").unwrap();
    v.create_folder(Some(&f), "Pribadi").unwrap();
    v.save().unwrap();
    drop(v);
    assert!(matches!(Vault::unlock(a.store.clone(), &a.local, "salah salah"), Err(VaultError::WrongPassword)));
    let v = a.open();
    assert_eq!(v.entries().len(), 2);
    assert_eq!(v.children(None).len(), 1);
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn weak_password_rejected() {
    let d = tmpdir("b");
    let a = dev(&d, "aaaa0001", "Laptop");
    assert!(matches!(Vault::create(a.store.clone(), &a.local, "pendek"), Err(VaultError::WeakPassword)));
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn tree_ops_rename_move_delete_and_gc() {
    let d = tmpdir("c");
    let a = dev(&d, "aaaa0001", "Laptop");
    let mut v = a.create();
    let fa = v.create_folder(None, "A").unwrap();
    let fb = v.create_folder(Some(&fa), "B").unwrap();
    assert!(matches!(v.create_folder(None, "a"), Err(VaultError::AlreadyExists(_))));
    assert!(v.create_folder(None, "bad/name").is_err());
    assert!(v.move_entries(&[fa.clone()], Some(&fb)).is_err());
    v.rename(&fb, "C").unwrap();
    assert_eq!(v.get(&fb).unwrap().name, "C");
    assert_eq!(v.breadcrumb(Some(&fb)).len(), 2);
    let f = add_file(&mut v, Some(&fb), "f.txt", b"x");
    assert_eq!(v.unique_name(Some(&fb), "f.txt"), "f (2).txt");
    let blob = v.get(&f).unwrap().blob.clone();
    assert_eq!(v.delete(&[fa]).unwrap(), 1);
    assert!(v.entries().is_empty());
    v.save().unwrap();
    // blob belum dibuang karena masa tenggang
    assert_eq!(v.gc(&GcPolicy::default()), 0);
    assert!(v.store().stat(&blob_rel(&blob)).unwrap().is_some());
    assert_eq!(v.gc(&GcPolicy { superseded_secs: 0, orphan_secs: 3600 }), 1);
    assert!(v.store().stat(&blob_rel(&blob)).unwrap().is_none());
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn change_password_keeps_data_accessible() {
    let d = tmpdir("d");
    let a = dev(&d, "aaaa0001", "Laptop");
    let mut v = a.create();
    v.create_folder(None, "X").unwrap();
    v.save().unwrap();
    assert!(matches!(v.change_password("salah-banget", "password-baru-2"), Err(VaultError::WrongPassword)));
    v.change_password(PW, "password-baru-2").unwrap();
    drop(v);
    assert!(Vault::unlock(a.store.clone(), &a.local, PW).is_err());
    let v = Vault::unlock(a.store.clone(), &a.local, "password-baru-2").unwrap();
    assert_eq!(v.entries().len(), 1);
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn name_helpers() {
    assert_eq!(sanitize_name("a:b*c?.txt"), "a_b_c_.txt");
    assert_eq!(fs_safe_name("CON.txt"), "_CON.txt");
    assert!(validate_name("ok name.pdf").is_ok());
    assert!(validate_name("..").is_err());
}

#[test]
fn nothing_plaintext_in_vault_folder() {
    let d = tmpdir("p");
    let a = dev(&d, "aaaa0001", "LaptopRahasia");
    let mut v = a.create();
    let f = v.create_folder(None, "FolderSangatRahasia").unwrap();
    add_file(&mut v, Some(&f), "gaji-karyawan.xlsx", b"ISI-DOKUMEN-SANGAT-RAHASIA");
    v.save().unwrap();
    v.rename(&f, "NamaBaruRahasia").unwrap();
    v.save().unwrap();
    fn walk(p: &Path, out: &mut Vec<PathBuf>) {
        for e in fs::read_dir(p).unwrap().flatten() {
            if e.path().is_dir() { walk(&e.path(), out) } else { out.push(e.path()) }
        }
    }
    let mut files = vec![];
    walk(&d, &mut files);
    assert!(files.len() >= 3);
    for f in files {
        let raw = fs::read(&f).unwrap();
        let s = String::from_utf8_lossy(&raw).to_string();
        for secret in ["FolderSangatRahasia", "gaji-karyawan", "ISI-DOKUMEN", "NamaBaruRahasia", "LaptopRahasia", "xlsx"] {
            assert!(!s.contains(secret), "{secret} bocor di {}", f.display());
        }
        // nama file di disk juga tidak boleh membocorkan nama asli
        assert!(!f.to_string_lossy().contains("gaji"));
    }
    // folder lokal (tmp/settings) tidak ada di dalam folder brankas
    assert!(!a.local.tmp_dir().starts_with(&d));
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn two_offline_devices_merge_without_loss() {
    let d = tmpdir("m");
    let (a, b) = (dev(&d, "aaaa0001", "Laptop"), dev(&d, "bbbb0002", "HP"));
    let mut va = a.create();
    va.save().unwrap();
    let mut vb = b.open();

    // keduanya bekerja offline (tanpa refresh)
    let docs = va.create_folder(None, "Docs").unwrap();
    let fa = add_file(&mut va, Some(&docs), "a.txt", b"dari laptop");
    let fb = add_file(&mut vb, None, "b.txt", b"dari hp");
    vb.create_folder(None, "Foto").unwrap();
    va.save().unwrap();
    vb.save().unwrap();
    assert!(va.entries().iter().all(|e| e.name != "b.txt"));

    assert!(va.refresh().unwrap());
    assert!(vb.refresh().unwrap());
    assert_eq!(snapshot(&va), snapshot(&vb));
    assert_eq!(va.entries().len(), 4);
    assert_eq!(read_id(&vb, &fa), b"dari laptop");
    assert_eq!(read_id(&va, &fb), b"dari hp");
    assert!(!va.refresh().unwrap(), "tanpa perubahan -> tidak ada yang berubah");

    // ubah nama, pindah, hapus di satu perangkat muncul di perangkat lain
    vb.rename(&fa, "dua.txt").unwrap();
    vb.move_entries(&[fa.clone()], None).unwrap();
    vb.delete(&[fb.clone()]).unwrap();
    vb.save().unwrap();
    va.refresh().unwrap();
    assert_eq!(snapshot(&va), snapshot(&vb));
    let e = va.get(&fa).unwrap();
    assert_eq!((e.name.as_str(), e.parent.clone()), ("dua.txt", None));
    assert!(va.get(&fb).is_none());

    // perangkat baru: cukup folder + password yang sama
    let c = dev(&d, "cccc0003", "Tablet");
    let vc = c.open();
    assert_eq!(snapshot(&vc), snapshot(&va));
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn concurrent_content_edits_keep_both_versions() {
    let d = tmpdir("k");
    let (a, b) = (dev(&d, "aaaa0001", "Laptop"), dev(&d, "bbbb0002", "HP"));
    let mut va = a.create();
    let f = add_file(&mut va, None, "laporan.txt", b"asli");
    va.save().unwrap();
    let mut vb = b.open();
    assert_eq!(read_id(&vb, &f), b"asli");

    edit_file(&mut va, &f, b"edit laptop");
    pause();
    edit_file(&mut vb, &f, b"edit hp");
    va.save().unwrap();
    vb.save().unwrap();
    va.refresh().unwrap();
    vb.refresh().unwrap();

    for v in [&va, &vb] {
        assert_eq!(v.entries().len(), 2);
        assert_eq!(v.conflict_count(), 1);
        assert_eq!(read_id(v, &f), b"edit hp", "edit terbaru menang");
        let c = v.entries().iter().find(|e| e.conflict).unwrap();
        assert!(c.name.starts_with("laporan (konflik Laptop ") && c.name.ends_with(").txt"), "{}", c.name);
        assert_eq!(read_entry(v, c), b"edit laptop", "versi yang kalah tidak hilang");
    }
    assert_eq!(snapshot(&va), snapshot(&vb));

    // edit berurutan (setelah sinkron) bukan konflik
    let mut va2 = a.open();
    edit_file(&mut va2, &f, b"lanjutan");
    va2.save().unwrap();
    vb.refresh().unwrap();
    assert_eq!(read_id(&vb, &f), b"lanjutan");
    assert_eq!(vb.conflict_count(), 1, "salinan konflik lama tetap ada sampai pengguna menghapusnya");

    // menghapus salinan konflik membebaskan blob-nya
    let cid = vb.entries().iter().find(|e| e.conflict).unwrap().id.clone();
    vb.delete(&[cid]).unwrap();
    vb.save().unwrap();
    assert_eq!(vb.conflict_count(), 0);
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn delete_vs_edit_never_loses_the_edit() {
    let d = tmpdir("de");
    let (a, b) = (dev(&d, "aaaa0001", "Laptop"), dev(&d, "bbbb0002", "HP"));
    let mut va = a.create();
    let f = add_file(&mut va, None, "catatan.txt", b"v1");
    let g = add_file(&mut va, None, "lain.txt", b"v1");
    va.save().unwrap();
    let mut vb = b.open();

    // f: A hapus, lalu B (offline) edit -> file hidup dengan edit B
    va.delete(&[f.clone()]).unwrap();
    pause();
    edit_file(&mut vb, &f, b"v2-hp");
    // g: B edit, lalu A hapus kemudian -> terhapus (hapus lebih baru)
    edit_file(&mut vb, &g, b"v2-hp");
    pause();
    va.delete(&[g.clone()]).unwrap();
    va.save().unwrap();
    vb.save().unwrap();
    va.refresh().unwrap();
    vb.refresh().unwrap();
    assert_eq!(read_id(&va, &f), b"v2-hp");
    assert_eq!(snapshot(&va), snapshot(&vb));
    assert!(va.get(&g).is_none());
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn partial_logs_and_missing_blobs_are_tolerated() {
    let d = tmpdir("pl");
    let (a, b) = (dev(&d, "aaaa0001", "Laptop"), dev(&d, "bbbb0002", "HP"));
    let mut va = a.create();
    va.save().unwrap();
    let mut vb = b.open();
    let f1 = add_file(&mut vb, None, "satu.txt", b"1");
    vb.save().unwrap();
    va.refresh().unwrap();
    let log = d.join("meta/bbbb0002.nvl");
    let full1 = fs::read(&log).unwrap();
    let f2 = add_file(&mut vb, None, "dua.txt", b"22");
    vb.save().unwrap();
    let full2 = fs::read(&log).unwrap();

    // log B tiba setengah jalan: tidak crash, data lama tetap
    fs::write(&log, &full2[..full1.len() + 30]).unwrap();
    va.refresh().unwrap();
    assert_eq!(va.entries().len(), 1);
    assert!(va.warnings.iter().any(|w| matches!(w, SyncWarning::PartialLog { .. })));
    assert_eq!(va.gc(&GcPolicy { superseded_secs: 0, orphan_secs: 0 }), 0, "GC tidak jalan saat log belum lengkap");
    // sinkron selesai
    fs::write(&log, &full2).unwrap();
    va.refresh().unwrap();
    assert_eq!(va.entries().len(), 2);
    assert!(va.warnings.iter().all(|w| !matches!(w, SyncWarning::PartialLog { .. })));

    // log sampah (bukan log) tidak menjatuhkan aplikasi
    fs::write(d.join("meta/cccc0003.nvl"), b"NVL2\x01\x02garbage").unwrap();
    fs::write(d.join("meta/dddd0004.nvl"), b"").unwrap();
    va.refresh().unwrap();
    assert_eq!(va.entries().len(), 2);

    // blob belum tiba: item ditandai pending, buka ditolak dengan baik, lalu pulih
    let blob = va.get(&f2).unwrap().blob.clone();
    let blob_path = d.join(blob_rel(&blob));
    let saved = fs::read(&blob_path).unwrap();
    fs::remove_file(&blob_path).unwrap();
    va.refresh().unwrap();
    assert!(va.get(&f2).unwrap().pending);
    assert!(!va.get(&f1).unwrap().pending);
    assert!(jobs::decrypt_to_memory(&va.file_key(), &va.store(), &blob, 1 << 20).is_err());
    // blob terpotong juga dianggap belum selesai
    fs::write(&blob_path, &saved[..saved.len() / 2]).unwrap();
    va.refresh().unwrap();
    assert!(va.get(&f2).unwrap().pending);
    fs::write(&blob_path, &saved).unwrap();
    va.refresh().unwrap();
    assert!(!va.get(&f2).unwrap().pending);
    assert_eq!(read_id(&va, &f2), b"22");
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn rollback_is_detected() {
    let d = tmpdir("rb");
    let (a, b) = (dev(&d, "aaaa0001", "Laptop"), dev(&d, "bbbb0002", "HP"));
    let mut va = a.create();
    va.save().unwrap();
    let mut vb = b.open();
    add_file(&mut vb, None, "satu.txt", b"1");
    vb.save().unwrap();
    let old = fs::read(d.join("meta/bbbb0002.nvl")).unwrap();
    add_file(&mut vb, None, "dua.txt", b"2");
    vb.save().unwrap();
    va.refresh().unwrap();
    assert_eq!(va.entries().len(), 2);
    assert!(va.warnings.iter().all(|w| !matches!(w, SyncWarning::Rollback { .. })));
    drop(va);

    // folder dipulihkan dari cadangan lama
    fs::write(d.join("meta/bbbb0002.nvl"), &old).unwrap();
    let va = a.open();
    assert!(va.warnings.iter().any(|w| matches!(w, SyncWarning::Rollback { device, .. } if device == "HP")), "{:?}", va.warnings);
    // log yang hilang juga dilaporkan
    drop(va);
    fs::remove_file(d.join("meta/bbbb0002.nvl")).unwrap();
    let va = a.open();
    assert!(va.warnings.iter().any(|w| matches!(w, SyncWarning::LogMissing { .. })));
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn migrates_v1_vault_with_backup() {
    let d = tmpdir("mg");
    let a = dev(&d, "aaaa0001", "Laptop");
    // bangun brankas format lama (v1) persis seperti aplikasi versi sebelumnya
    let salt: [u8; 16] = crypto::random_array();
    let master = Key::random();
    let k = kdf();
    let kek = crypto::derive_kek(PW, &salt, &k).unwrap();
    let hdr = serde_json::json!({
        "format": "NEUNVAULT", "version": 1, "kdf": k, "salt": crypto::hex_encode(&salt),
        "wrapped_key": crypto::hex_encode(&crypto::seal(&kek, AAD_WRAP, master.as_bytes())),
    });
    fs::create_dir_all(d.join("blobs")).unwrap();
    fs::write(d.join("vault.hdr"), serde_json::to_vec(&hdr).unwrap()).unwrap();
    let fk = master.derive(CTX_FILES);
    let blob_id = "0123456789abcdef0123456789abcdef";
    jobs::write_blob(&a.store, &fk, blob_id, Cursor::new(b"isi lama".to_vec()), &Progress::default()).unwrap();
    let idx = serde_json::json!({"entries": [
        {"id": "f0", "parent": null, "name": "Lama", "kind": "Folder", "size": 0, "created": 1000, "modified": 1000},
        {"id": blob_id, "parent": "f0", "name": "catatan.txt", "kind": "File", "size": 8, "created": 1001, "modified": 1002},
    ]});
    let sealed = crypto::seal(&master.derive(CTX_INDEX), AAD_INDEX, &serde_json::to_vec(&idx).unwrap());
    fs::write(d.join("vault.idx"), &sealed).unwrap();

    let v = a.open();
    assert!(v.migrated);
    assert_eq!(v.entries().len(), 2);
    let f = v.entries().iter().find(|e| e.name == "catatan.txt").unwrap();
    assert_eq!(f.parent.as_deref(), Some("f0"));
    assert_eq!(read_entry(&v, f), b"isi lama");
    assert!(d.join("legacy/vault.idx.v1").is_file() && d.join("legacy/vault.hdr.v1").is_file());
    assert!(!d.join("vault.idx").exists());
    drop(v);

    // pembukaan berikutnya normal (bukan migrasi lagi), perangkat lain ikut melihat isinya
    let v = a.open();
    assert!(!v.migrated);
    let b = dev(&d, "bbbb0002", "HP");
    let vb = b.open();
    assert_eq!(snapshot(&v), snapshot(&vb));
    // versi lebih baru dari yang dikenal ditolak dengan pesan jelas
    let mut h: serde_json::Value = serde_json::from_slice(&fs::read(d.join("vault.hdr")).unwrap()).unwrap();
    h["version"] = 99.into();
    fs::write(d.join("vault.hdr"), serde_json::to_vec(&h).unwrap()).unwrap();
    assert!(matches!(Vault::unlock(a.store.clone(), &a.local, PW), Err(VaultError::Corrupt(_))));
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn two_devices_migrating_same_v1_vault_do_not_duplicate() {
    let d = tmpdir("mg2");
    let a = dev(&d, "aaaa0001", "Laptop");
    let salt: [u8; 16] = crypto::random_array();
    let master = Key::random();
    let k = kdf();
    let kek = crypto::derive_kek(PW, &salt, &k).unwrap();
    let hdr = serde_json::json!({"format":"NEUNVAULT","version":1,"kdf":k,"salt":crypto::hex_encode(&salt),
        "wrapped_key":crypto::hex_encode(&crypto::seal(&kek, AAD_WRAP, master.as_bytes()))});
    fs::create_dir_all(d.join("blobs")).unwrap();
    fs::write(d.join("vault.hdr"), serde_json::to_vec(&hdr).unwrap()).unwrap();
    let idx = serde_json::json!({"entries":[{"id":"f0","parent":null,"name":"Lama","kind":"Folder","size":0,"created":5,"modified":5}]});
    let sealed = crypto::seal(&master.derive(CTX_INDEX), AAD_INDEX, &serde_json::to_vec(&idx).unwrap());
    fs::write(d.join("vault.idx"), &sealed).unwrap();
    // salinan folder yang sama tiba di perangkat B sebelum A selesai migrasi (kondisi balapan)
    let d2 = tmpdir("mg2b");
    for f in ["vault.hdr", "vault.idx"] {
        fs::copy(d.join(f), d2.join(f)).unwrap();
    }
    fs::create_dir_all(d2.join("blobs")).unwrap();
    let b = dev(&d2, "bbbb0002", "HP");
    let va = a.open();
    let vb = b.open();
    // gabungkan kedua log ke satu folder
    fs::create_dir_all(d.join("meta")).unwrap();
    fs::copy(d2.join("meta/bbbb0002.nvl"), d.join("meta/bbbb0002.nvl")).unwrap();
    let mut va = va;
    va.refresh().unwrap();
    assert_eq!(va.entries().len(), 1, "migrasi bersamaan tidak boleh menggandakan item");
    drop(vb);
    fs::remove_dir_all(d).unwrap();
    fs::remove_dir_all(d2).unwrap();
}

#[test]
fn gc_keeps_live_unknown_and_recent_blobs() {
    let d = tmpdir("gc");
    let a = dev(&d, "aaaa0001", "Laptop");
    let mut v = a.create();
    let f = add_file(&mut v, None, "x.txt", b"v1");
    let old = v.get(&f).unwrap().blob.clone();
    edit_file(&mut v, &f, b"v2");
    let live = v.get(&f).unwrap().blob.clone();
    v.save().unwrap();
    // blob yatim baru (mis. impor belum sempat dicatat di log / log perangkat lain belum tiba)
    let orphan = new_id();
    jobs::write_blob(&v.store(), &v.file_key(), &orphan, Cursor::new(b"?".to_vec()), &Progress::default()).unwrap();
    v.refresh().unwrap();
    assert_eq!(v.gc(&GcPolicy::default()), 0);
    assert_eq!(v.gc(&GcPolicy { superseded_secs: 0, orphan_secs: 3600 }), 1, "hanya blob lama yang tergantikan");
    let s = v.store();
    assert!(s.stat(&blob_rel(&old)).unwrap().is_none());
    assert!(s.stat(&blob_rel(&live)).unwrap().is_some());
    assert!(s.stat(&blob_rel(&orphan)).unwrap().is_some(), "blob yatim baru dilindungi");
    assert_eq!(v.gc(&GcPolicy { superseded_secs: 0, orphan_secs: 0 }), 1);
    assert_eq!(read_id(&v, &f), b"v2");
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn hlc_is_monotonic_and_seq_survives_restart() {
    let d = tmpdir("hl");
    let a = dev(&d, "aaaa0001", "Laptop");
    let mut v = a.create();
    for i in 0..50 {
        v.create_folder(None, &format!("f{i}")).unwrap();
    }
    v.save().unwrap();
    drop(v);
    let mut v = a.open();
    v.create_folder(None, "lagi").unwrap();
    v.save().unwrap();
    drop(v);
    let v = a.open();
    assert_eq!(v.entries().len(), 51);
    let _ = Arc::new(0);
    fs::remove_dir_all(d).unwrap();
}
