//! Mesin sinkronisasi: log operasi per perangkat + penggabungan deterministik.
//!
//! Tata letak di folder brankas:
//! ```text
//! meta/<id-perangkat>.nvl   log terenkripsi milik SATU perangkat (hanya perangkat itu yang menulis)
//! ```
//! Setiap perubahan adalah operasi per-ID dengan cap waktu hybrid logical clock (HLC).
//! Penggabungan = last-writer-wins per field, dengan tombstone untuk hapus.
//! Dua perangkat yang mengubah ISI file yang sama (tidak saling mengetahui) menghasilkan
//! salinan konflik; blob bersifat immutable sehingga tidak ada isi yang tertimpa.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::crypto::{self, Key};
use crate::model::{split_ext, Entry, Kind};

pub const META_DIR: &str = "meta";
const LOG_MAGIC: &[u8; 4] = b"NVL2";
const AAD_LOG: &[u8] = b"neunvault/log/v2";
const MAX_FRAME: usize = 16 * 1024 * 1024;
/// Jumlah rekaman di log sendiri yang memicu pemadatan.
pub const COMPACT_THRESHOLD: usize = 4000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
pub struct Hlc {
    pub wall: u64,
    pub ctr: u32,
}

/// Urutan total antar-operasi: (HLC, id perangkat).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Stamp {
    pub hlc: Hlc,
    pub dev: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum Op {
    Create { kind: Kind, parent: Option<String>, name: String, created: i64 },
    Rename { name: String },
    Move { parent: Option<String> },
    /// `base` = blob yang dilihat perangkat saat mengedit (untuk mendeteksi edit yang konkuren).
    Content { blob: String, size: u64, base: Option<String>, modified: i64 },
    Delete,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rec {
    pub seq: u64,
    pub hlc: Hlc,
    pub id: String,
    pub op: Op,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub dev: String,
    pub rec: Rec,
}

impl Item {
    fn stamp(&self) -> Stamp {
        Stamp { hlc: self.rec.hlc, dev: self.dev.clone() }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LogHeader {
    pub dev: String,
    pub name: String,
    pub created_ms: u64,
}

// ------------------------------------------------------------------ kodek log
fn aad(dev: &str, seq: u64) -> Vec<u8> {
    let mut a = AAD_LOG.to_vec();
    a.extend_from_slice(dev.as_bytes());
    a.extend_from_slice(&seq.to_le_bytes());
    a
}

fn frame(key: &Key, dev: &str, seq: u64, plain: &[u8]) -> Vec<u8> {
    let sealed = crypto::seal(key, &aad(dev, seq), plain);
    let mut out = Vec::with_capacity(12 + sealed.len());
    out.extend_from_slice(&((8 + sealed.len()) as u32).to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&sealed);
    out
}

pub struct ParsedLog {
    pub header: Option<LogHeader>,
    pub recs: Vec<Rec>,
    /// Panjang byte awalan yang valid (dipakai untuk memotong ekor yang rusak).
    pub valid_len: usize,
    pub max_seq: u64,
    /// Ada sisa byte yang tak bisa dibaca (sinkronisasi belum selesai atau rusak).
    pub partial: bool,
}

/// Baca log. Tidak pernah panik: bagian yang belum lengkap/rusak diabaikan dan ditandai `partial`.
pub fn parse_log(key: &Key, dev: &str, bytes: &[u8]) -> ParsedLog {
    let mut out = ParsedLog { header: None, recs: vec![], valid_len: 0, max_seq: 0, partial: false };
    if bytes.is_empty() {
        return out;
    }
    if bytes.len() < 4 || &bytes[..4] != LOG_MAGIC {
        out.partial = true;
        return out;
    }
    let mut pos = 4;
    out.valid_len = 4;
    let mut last_seq: Option<u64> = None;
    while pos < bytes.len() {
        if pos + 4 > bytes.len() {
            out.partial = true;
            break;
        }
        let n = u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
        if !(8 + 40..=MAX_FRAME).contains(&n) || pos + 4 + n > bytes.len() {
            out.partial = true;
            break;
        }
        let seq = u64::from_le_bytes(bytes[pos + 4..pos + 12].try_into().unwrap());
        let sealed = &bytes[pos + 12..pos + 4 + n];
        let Ok(plain) = crypto::open(key, &aad(dev, seq), sealed) else {
            out.partial = true;
            break;
        };
        if out.header.is_none() {
            let ok = seq == 0 && serde_json::from_slice::<LogHeader>(&plain).map(|h| h.dev == dev).unwrap_or(false);
            if !ok {
                out.partial = true;
                break;
            }
            out.header = serde_json::from_slice(&plain).ok();
        } else {
            let Ok(rec) = serde_json::from_slice::<Rec>(&plain) else {
                out.partial = true;
                break;
            };
            if rec.seq != seq || last_seq.is_some_and(|l| seq <= l) {
                out.partial = true;
                break;
            }
            last_seq = Some(seq);
            out.max_seq = seq;
            out.recs.push(rec);
        }
        pos += 4 + n;
        out.valid_len = pos;
    }
    out
}

/// Log milik perangkat ini (satu-satunya yang kita tulis).
pub struct OwnLog {
    pub dev: String,
    pub name: String,
    bytes: Vec<u8>,
    pub recs: Vec<Rec>,
    pub next_seq: u64,
}

impl OwnLog {
    pub fn rel(dev: &str) -> String {
        format!("{META_DIR}/{dev}.nvl")
    }

    pub fn empty(dev: &str, name: &str, min_next_seq: u64) -> OwnLog {
        OwnLog { dev: dev.into(), name: name.into(), bytes: vec![], recs: vec![], next_seq: min_next_seq.max(1) }
    }

    /// Lanjutkan dari log yang sudah ada di disk (ekor rusak dibuang).
    pub fn resume(dev: &str, name: &str, raw: &[u8], p: ParsedLog, min_next_seq: u64) -> OwnLog {
        let keep = if p.header.is_some() { raw[..p.valid_len].to_vec() } else { vec![] };
        let recs = if p.header.is_some() { p.recs } else { vec![] };
        let next = (p.max_seq + 1).max(min_next_seq).max(1);
        OwnLog { dev: dev.into(), name: name.into(), bytes: keep, recs, next_seq: next }
    }

    fn header_frame(&self, key: &Key) -> Vec<u8> {
        let h = LogHeader { dev: self.dev.clone(), name: self.name.clone(), created_ms: 0 };
        let mut out = LOG_MAGIC.to_vec();
        out.extend(frame(key, &self.dev, 0, &serde_json::to_vec(&h).unwrap()));
        out
    }

    /// Bytes file baru bila `new` ditambahkan.
    pub fn encode_with(&self, key: &Key, new: &[Rec]) -> Vec<u8> {
        let mut b = if self.bytes.is_empty() { self.header_frame(key) } else { self.bytes.clone() };
        for r in new {
            b.extend(frame(key, &self.dev, r.seq, &serde_json::to_vec(r).unwrap()));
        }
        b
    }

    /// Dipanggil setelah `encode_with` berhasil ditulis ke disk.
    pub fn commit(&mut self, bytes: Vec<u8>, new: Vec<Rec>) {
        self.bytes = bytes;
        self.recs.extend(new);
    }

    pub fn needs_compaction(&self) -> bool {
        self.recs.len() > COMPACT_THRESHOLD
    }

    /// Simpan hanya operasi terbaru per (id, register). Aman karena semantiknya LWW per register.
    pub fn compacted(&self, key: &Key) -> (Vec<u8>, Vec<Rec>) {
        let mut latest: HashMap<(String, u8), usize> = HashMap::new();
        for (i, r) in self.recs.iter().enumerate() {
            let reg = match r.op {
                Op::Create { .. } => 0,
                Op::Rename { .. } => 1,
                Op::Move { .. } => 2,
                Op::Content { .. } => 3,
                Op::Delete => 4,
            };
            if reg == 0 {
                continue; // Create selalu dipertahankan
            }
            latest.insert((r.id.clone(), reg), i);
        }
        let keep: Vec<Rec> = self
            .recs
            .iter()
            .enumerate()
            .filter(|(i, r)| matches!(r.op, Op::Create { .. }) || latest.values().any(|v| v == i))
            .map(|(_, r)| r.clone())
            .collect();
        let mut tmp = OwnLog { dev: self.dev.clone(), name: self.name.clone(), bytes: vec![], recs: vec![], next_seq: self.next_seq };
        let bytes = tmp.encode_with(key, &keep);
        tmp.recs = keep.clone();
        (bytes, keep)
    }

    pub fn replace(&mut self, bytes: Vec<u8>, recs: Vec<Rec>) {
        self.bytes = bytes;
        self.recs = recs;
    }
}

// ------------------------------------------------------------------ penggabungan
#[derive(Default)]
pub struct Tree {
    pub entries: Vec<Entry>,
    /// Blob yang dipakai item yang masih ada.
    pub live_blobs: HashSet<String>,
    /// Semua blob yang pernah dirujuk operasi apa pun.
    pub known_blobs: HashSet<String>,
    /// Jumlah salinan konflik aktif.
    pub conflicts: usize,
    /// Operasi untuk item yang pembuatannya belum terlihat (log perangkat lain belum tersinkron).
    pub orphan_ops: usize,
}

#[derive(Default)]
struct Node {
    create: Option<(Stamp, Kind, i64)>,
    name: Option<(Stamp, String)>,
    parent: Option<(Stamp, Option<String>)>,
    contents: Vec<(Stamp, String, u64, Option<String>, i64)>,
    delete: Option<Stamp>,
    derived: bool,
}

fn set_lww<T>(slot: &mut Option<(Stamp, T)>, s: Stamp, v: T) {
    if slot.as_ref().is_none_or(|(old, _)| s >= *old) {
        *slot = Some((s, v));
    }
}

impl Node {
    fn max_content(&self) -> Option<&Stamp> {
        self.contents.iter().map(|c| &c.0).max()
    }
    fn deleted(&self) -> bool {
        match (&self.delete, self.max_content()) {
            (Some(d), Some(c)) => c < d, // edit isi yang lebih baru dari hapus = file hidup lagi
            (Some(_), None) => true,
            _ => false,
        }
    }
}

pub fn conflict_id(entry_id: &str, blob: &str) -> String {
    let h = blake3::hash(format!("neunvault-conflict|{entry_id}|{blob}").as_bytes());
    h.to_hex()[..32].to_string()
}

fn conflict_name(name: &str, dev_name: &str, wall_ms: u64) -> String {
    let (stem, ext) = split_ext(name);
    let date = chrono::DateTime::from_timestamp((wall_ms / 1000) as i64, 0)
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "?".into());
    let dev = crate::vault::sanitize_name(dev_name);
    format!("{stem} (konflik {dev} {date}){ext}")
}

pub fn merge(items: &[Item], dev_names: &HashMap<String, String>) -> Tree {
    let mut sorted: Vec<&Item> = items.iter().collect();
    sorted.sort_by(|a, b| a.stamp().cmp(&b.stamp()).then(a.rec.seq.cmp(&b.rec.seq)));

    let mut nodes: BTreeMap<String, Node> = BTreeMap::new();
    for it in sorted {
        let st = it.stamp();
        let n = nodes.entry(it.rec.id.clone()).or_default();
        match &it.rec.op {
            Op::Create { kind, parent, name, created } => {
                if n.create.is_none() {
                    n.create = Some((st.clone(), *kind, *created));
                }
                set_lww(&mut n.name, st.clone(), name.clone());
                set_lww(&mut n.parent, st, parent.clone());
            }
            Op::Rename { name } => set_lww(&mut n.name, st, name.clone()),
            Op::Move { parent } => set_lww(&mut n.parent, st, parent.clone()),
            Op::Content { blob, size, base, modified } => {
                n.contents.push((st, blob.clone(), *size, base.clone(), *modified));
            }
            Op::Delete => {
                if n.delete.as_ref().is_none_or(|d| st > *d) {
                    n.delete = Some(st);
                }
            }
        }
    }

    let mut tree = Tree::default();
    for n in nodes.values() {
        for c in &n.contents {
            tree.known_blobs.insert(c.1.clone());
        }
    }

    // Deteksi edit isi yang konkuren pada item asli.
    let mut derived: Vec<(String, Node)> = vec![];
    for (id, n) in nodes.iter() {
        let Some((_, Kind::File, _)) = &n.create else { continue };
        if n.contents.len() < 2 {
            continue;
        }
        let mut uniq: BTreeMap<&str, &(Stamp, String, u64, Option<String>, i64)> = BTreeMap::new();
        for c in &n.contents {
            let e = uniq.entry(c.1.as_str()).or_insert(c);
            if c.0 > e.0 {
                *e = c;
            }
        }
        let bases: HashSet<&str> = uniq.values().filter_map(|c| c.3.as_deref()).collect();
        let mut heads: Vec<_> = uniq.values().filter(|c| !bases.contains(c.1.as_str())).copied().collect();
        if heads.is_empty() {
            heads = uniq.values().copied().collect();
        }
        if heads.len() < 2 {
            continue;
        }
        heads.sort_by(|a, b| a.0.cmp(&b.0));
        let winner_blob = heads.last().unwrap().1.clone();
        let orig_name = n.name.as_ref().map(|x| x.1.clone()).unwrap_or_default();
        let orig_parent = n.parent.as_ref().and_then(|x| x.1.clone());
        for loser in heads.iter().filter(|c| c.1 != winner_blob) {
            let dev_name = dev_names.get(&loser.0.dev).cloned().unwrap_or_else(|| loser.0.dev.chars().take(6).collect());
            let mut d = Node { derived: true, ..Default::default() };
            d.create = Some((loser.0.clone(), Kind::File, loser.4));
            d.name = Some((loser.0.clone(), conflict_name(&orig_name, &dev_name, loser.0.hlc.wall)));
            d.parent = Some((loser.0.clone(), orig_parent.clone()));
            d.contents.push((loser.0.clone(), loser.1.clone(), loser.2, None, loser.4));
            derived.push((conflict_id(id, &loser.1), d));
        }
    }
    for (id, d) in derived {
        let n = nodes.entry(id).or_default();
        n.derived = true;
        if n.create.is_none() {
            n.create = d.create;
        }
        let (name, parent) = (d.name.unwrap(), d.parent.unwrap());
        set_lww(&mut n.name, name.0, name.1);
        set_lww(&mut n.parent, parent.0, parent.1);
        if !n.contents.iter().any(|c| c.1 == d.contents[0].1) {
            n.contents.extend(d.contents);
        }
    }

    // Bangun entri.
    let mut create_stamp: HashMap<String, Stamp> = HashMap::new();
    for (id, n) in &nodes {
        let Some((cst, kind, created)) = &n.create else {
            tree.orphan_ops += 1;
            continue;
        };
        if n.deleted() {
            continue;
        }
        let name = n.name.as_ref().map(|x| x.1.clone()).unwrap_or_else(|| "tanpa-nama".into());
        let parent = n.parent.as_ref().and_then(|x| x.1.clone());
        let touch = [n.name.as_ref().map(|x| x.0.hlc.wall), n.parent.as_ref().map(|x| x.0.hlc.wall)]
            .into_iter()
            .flatten()
            .max()
            .unwrap_or(0)
            / 1000;
        let (blob, size, modified) = match kind {
            Kind::Folder => (String::new(), 0, (*created).max(touch as i64)),
            Kind::File => match n.contents.iter().max_by(|a, b| a.0.cmp(&b.0)) {
                Some(c) => (c.1.clone(), c.2, c.4.max(touch as i64)),
                None => (String::new(), 0, *created),
            },
        };
        if !blob.is_empty() {
            tree.live_blobs.insert(blob.clone());
        }
        if n.derived {
            tree.conflicts += 1;
        }
        create_stamp.insert(id.clone(), cst.clone());
        tree.entries.push(Entry {
            id: id.clone(),
            parent,
            name,
            kind: *kind,
            size,
            created: *created,
            modified,
            blob,
            pending: false,
            conflict: n.derived,
        });
    }

    fix_structure(&mut tree.entries, &create_stamp);
    tree
}

/// Selamatkan anak dari folder yang hilang, putus siklus, dan beri nama unik per folder.
fn fix_structure(entries: &mut [Entry], create_stamp: &HashMap<String, Stamp>) {
    let folders: HashSet<String> = entries.iter().filter(|e| e.is_folder()).map(|e| e.id.clone()).collect();
    for e in entries.iter_mut() {
        if e.parent.as_ref().is_some_and(|p| !folders.contains(p) || *p == e.id) {
            e.parent = None;
        }
    }
    // Siklus (mis. A dipindah ke B di satu perangkat, B ke A di perangkat lain).
    let idx: HashMap<String, usize> = entries.iter().enumerate().map(|(i, e)| (e.id.clone(), i)).collect();
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by(|a, b| entries[*a].id.cmp(&entries[*b].id));
    let mut verified: HashSet<usize> = HashSet::new();
    for start in order {
        let mut path: Vec<usize> = vec![];
        let mut cur = Some(start);
        while let Some(c) = cur {
            if verified.contains(&c) {
                break;
            }
            if let Some(pos) = path.iter().position(|x| *x == c) {
                let cycle = &path[pos..];
                let cut = *cycle.iter().max_by(|a, b| entries[**a].id.cmp(&entries[**b].id)).unwrap();
                entries[cut].parent = None;
                break;
            }
            path.push(c);
            cur = entries[c].parent.as_ref().and_then(|p| idx.get(p).copied());
        }
        verified.extend(path);
    }
    // Nama bentrok dalam satu folder (dibuat bersamaan di dua perangkat).
    let mut groups: BTreeMap<(Option<String>, String), Vec<usize>> = BTreeMap::new();
    for (i, e) in entries.iter().enumerate() {
        groups.entry((e.parent.clone(), e.name.to_lowercase())).or_default().push(i);
    }
    let mut taken: HashMap<Option<String>, HashSet<String>> = HashMap::new();
    for e in entries.iter() {
        taken.entry(e.parent.clone()).or_default().insert(e.name.to_lowercase());
    }
    for (_, mut g) in groups {
        if g.len() < 2 {
            continue;
        }
        g.sort_by(|a, b| {
            let (ea, eb) = (&entries[*a], &entries[*b]);
            create_stamp.get(&ea.id).cmp(&create_stamp.get(&eb.id)).then(ea.id.cmp(&eb.id))
        });
        for i in g.into_iter().skip(1) {
            let (stem, ext) = split_ext(&entries[i].name);
            let set = taken.get_mut(&entries[i].parent).unwrap();
            let mut n = 2;
            loop {
                let cand = format!("{stem} ({n}){ext}");
                if set.insert(cand.to_lowercase()) {
                    entries[i].name = cand;
                    break;
                }
                n += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn it(dev: &str, seq: u64, wall: u64, id: &str, op: Op) -> Item {
        Item { dev: dev.into(), rec: Rec { seq, hlc: Hlc { wall, ctr: 0 }, id: id.into(), op } }
    }
    fn file(dev: &str, seq: u64, wall: u64, id: &str, parent: Option<&str>, name: &str, blob: &str) -> Vec<Item> {
        vec![
            it(dev, seq, wall, id, Op::Create { kind: Kind::File, parent: parent.map(Into::into), name: name.into(), created: 1 }),
            it(dev, seq + 1, wall, id, Op::Content { blob: blob.into(), size: 3, base: None, modified: 1 }),
        ]
    }
    fn folder(dev: &str, seq: u64, wall: u64, id: &str, parent: Option<&str>, name: &str) -> Item {
        it(dev, seq, wall, id, Op::Create { kind: Kind::Folder, parent: parent.map(Into::into), name: name.into(), created: 1 })
    }
    fn names() -> HashMap<String, String> {
        HashMap::from([("a".to_string(), "Laptop".to_string()), ("b".to_string(), "HP".to_string())])
    }
    fn find<'a>(t: &'a Tree, name: &str) -> Option<&'a Entry> {
        t.entries.iter().find(|e| e.name == name)
    }

    #[test]
    fn lww_rename_and_move_are_order_independent() {
        let mut items = file("a", 1, 100, "f1", None, "a.txt", "b1");
        items.push(folder("a", 3, 101, "d1", None, "Dok"));
        items.push(it("a", 4, 200, "f1", Op::Rename { name: "dari-a.txt".into() }));
        items.push(it("b", 1, 300, "f1", Op::Rename { name: "dari-b.txt".into() }));
        items.push(it("b", 2, 150, "f1", Op::Move { parent: Some("d1".into()) }));
        let t1 = merge(&items, &names());
        items.reverse();
        let t2 = merge(&items, &names());
        let f = t1.entries.iter().find(|e| e.id == "f1").unwrap();
        assert_eq!(f.name, "dari-b.txt");
        assert_eq!(f.parent.as_deref(), Some("d1"));
        let g = t2.entries.iter().find(|e| e.id == "f1").unwrap();
        assert_eq!((&f.name, &f.parent), (&g.name, &g.parent));
    }

    #[test]
    fn delete_vs_rename_deletes_but_newer_content_resurrects() {
        let mut items = file("a", 1, 100, "f1", None, "a.txt", "b1");
        items.push(it("b", 1, 200, "f1", Op::Delete));
        items.push(it("a", 3, 250, "f1", Op::Rename { name: "baru.txt".into() }));
        let t = merge(&items, &names());
        assert!(t.entries.is_empty(), "rename tidak boleh membangkitkan file yang dihapus");
        assert!(t.known_blobs.contains("b1") && !t.live_blobs.contains("b1"));

        items.push(it("a", 4, 300, "f1", Op::Content { blob: "b2".into(), size: 5, base: Some("b1".into()), modified: 9 }));
        let t = merge(&items, &names());
        assert_eq!(t.entries.len(), 1);
        assert_eq!(t.entries[0].blob, "b2", "edit isi yang lebih baru dari hapus menyelamatkan data");
    }

    #[test]
    fn concurrent_content_edit_makes_conflict_copy_and_sequential_edit_does_not() {
        let mut items = file("a", 1, 100, "f1", None, "laporan.pdf", "b0");
        // a lalu b mengedit secara berurutan (b melihat edit a): bukan konflik
        items.push(it("a", 3, 200, "f1", Op::Content { blob: "b1".into(), size: 1, base: Some("b0".into()), modified: 2 }));
        items.push(it("b", 1, 300, "f1", Op::Content { blob: "b2".into(), size: 1, base: Some("b1".into()), modified: 3 }));
        let t = merge(&items, &names());
        assert_eq!(t.entries.len(), 1);
        assert_eq!(t.conflicts, 0);
        assert_eq!(t.entries[0].blob, "b2");

        // edit konkuren: sama-sama berbasis b0
        let mut items = file("a", 1, 100, "f1", None, "laporan.pdf", "b0");
        items.push(it("a", 3, 200, "f1", Op::Content { blob: "ba".into(), size: 1, base: Some("b0".into()), modified: 2 }));
        items.push(it("b", 1, 1_700_000_000_000, "f1", Op::Content { blob: "bb".into(), size: 1, base: Some("b0".into()), modified: 3 }));
        let t = merge(&items, &names());
        assert_eq!(t.entries.len(), 2);
        assert_eq!(t.conflicts, 1);
        assert_eq!(find(&t, "laporan.pdf").unwrap().blob, "bb", "yang terbaru menang");
        let c = t.entries.iter().find(|e| e.conflict).unwrap();
        assert_eq!(c.blob, "ba");
        assert_eq!(c.name, "laporan (konflik Laptop 1970-01-01).pdf");
        assert!(t.live_blobs.contains("ba") && t.live_blobs.contains("bb") && !t.live_blobs.contains("b0"));

        // hasilnya sama persis di perangkat lain (urutan input berbeda)
        items.reverse();
        let t2 = merge(&items, &names());
        let mut x: Vec<_> = t.entries.iter().map(|e| (e.id.clone(), e.name.clone(), e.blob.clone())).collect();
        let mut y: Vec<_> = t2.entries.iter().map(|e| (e.id.clone(), e.name.clone(), e.blob.clone())).collect();
        x.sort();
        y.sort();
        assert_eq!(x, y);
    }

    #[test]
    fn deleting_conflict_copy_hides_it_and_frees_blob() {
        let mut items = file("a", 1, 100, "f1", None, "x.txt", "b0");
        items.push(it("a", 3, 200, "f1", Op::Content { blob: "ba".into(), size: 1, base: Some("b0".into()), modified: 2 }));
        items.push(it("b", 1, 300, "f1", Op::Content { blob: "bb".into(), size: 1, base: Some("b0".into()), modified: 3 }));
        let cid = conflict_id("f1", "ba");
        items.push(it("a", 4, 400, &cid, Op::Delete));
        let t = merge(&items, &names());
        assert_eq!(t.entries.len(), 1);
        assert!(!t.live_blobs.contains("ba"));
    }

    #[test]
    fn same_name_created_on_two_devices_and_cycles_and_orphans() {
        let mut items = vec![folder("a", 1, 10, "A", None, "A"), folder("a", 2, 11, "B", None, "B")];
        items.extend(file("a", 3, 20, "x1", None, "foto.jpg", "bx1"));
        items.extend(file("b", 1, 30, "x2", None, "Foto.jpg", "bx2"));
        // siklus: perangkat a memindah A ke dalam B, perangkat b memindah B ke dalam A
        items.push(it("a", 5, 40, "A", Op::Move { parent: Some("B".into()) }));
        items.push(it("b", 3, 41, "B", Op::Move { parent: Some("A".into()) }));
        // anak dari folder yang dihapus
        items.push(folder("a", 6, 50, "G", None, "Gone"));
        items.extend(file("b", 4, 51, "y", Some("G"), "anak.txt", "by"));
        items.push(it("a", 7, 60, "G", Op::Delete));
        // operasi untuk item yang belum terlihat
        items.push(it("b", 6, 70, "hantu", Op::Rename { name: "z".into() }));
        let t = merge(&items, &names());
        let foto: Vec<_> = t.entries.iter().filter(|e| e.name.to_lowercase().starts_with("foto")).collect();
        assert_eq!(foto.len(), 2);
        assert_ne!(foto[0].name.to_lowercase(), foto[1].name.to_lowercase());
        let roots_of_cycle = t.entries.iter().filter(|e| (e.id == "A" || e.id == "B") && e.parent.is_none()).count();
        assert_eq!(roots_of_cycle, 1, "tepat satu dari siklus dilepas ke root");
        assert_eq!(t.entries.iter().find(|e| e.id == "y").unwrap().parent, None, "anak diselamatkan ke root");
        assert_eq!(t.orphan_ops, 1);
        assert!(t.entries.iter().all(|e| e.id != "G"));
    }

    #[test]
    fn log_roundtrip_partial_tail_tamper_and_replay() {
        let key = Key::random();
        let mut log = OwnLog::empty("dev1", "Laptop", 1);
        let r1 = Rec { seq: 1, hlc: Hlc { wall: 5, ctr: 0 }, id: "x".into(), op: Op::Delete };
        let r2 = Rec { seq: 2, hlc: Hlc { wall: 6, ctr: 0 }, id: "y".into(), op: Op::Rename { name: "rahasia-nama".into() } };
        let bytes = log.encode_with(&key, &[r1.clone(), r2.clone()]);
        log.commit(bytes.clone(), vec![r1.clone(), r2.clone()]);
        assert!(!String::from_utf8_lossy(&bytes).contains("rahasia-nama"));

        let p = parse_log(&key, "dev1", &bytes);
        assert!(!p.partial && p.recs == vec![r1.clone(), r2.clone()] && p.max_seq == 2);
        assert_eq!(p.header.as_ref().unwrap().name, "Laptop");

        // terpotong di mana saja: tidak panik, tidak ada rekaman palsu
        for cut in 0..bytes.len() {
            let p = parse_log(&key, "dev1", &bytes[..cut]);
            assert!(p.recs.len() <= 2);
            assert!(p.valid_len <= cut);
            if cut < bytes.len() {
                assert!(p.recs.len() < 2 || p.partial == (p.valid_len != cut));
            }
        }
        // ekor rusak: rekaman sebelumnya tetap terbaca
        let mut bad = bytes.clone();
        let n = bad.len();
        bad[n - 3] ^= 0xff;
        let p = parse_log(&key, "dev1", &bad);
        assert!(p.partial && p.recs == vec![r1.clone()]);
        // kunci salah / id perangkat salah (file disalin ke nama lain)
        assert!(parse_log(&Key::random(), "dev1", &bytes).header.is_none());
        assert!(parse_log(&key, "dev2", &bytes).header.is_none());
        // resume membuang ekor rusak dan melanjutkan seq
        let p = parse_log(&key, "dev1", &bad);
        let own = OwnLog::resume("dev1", "Laptop", &bad, p, 1);
        assert_eq!(own.next_seq, 2);
    }

    #[test]
    fn compaction_keeps_latest_per_register_and_same_merge_result() {
        let key = Key::random();
        let mut own = OwnLog::empty("a", "Laptop", 1);
        let mut recs = vec![];
        let mut seq = 1;
        let mut push = |id: &str, op: Op, recs: &mut Vec<Rec>| {
            recs.push(Rec { seq, hlc: Hlc { wall: seq * 10, ctr: 0 }, id: id.into(), op });
            seq += 1;
        };
        push("f", Op::Create { kind: Kind::File, parent: None, name: "a".into(), created: 1 }, &mut recs);
        push("f", Op::Content { blob: "b1".into(), size: 1, base: None, modified: 1 }, &mut recs);
        for i in 0..5 {
            push("f", Op::Rename { name: format!("n{i}") }, &mut recs);
        }
        push("f", Op::Content { blob: "b2".into(), size: 2, base: Some("b1".into()), modified: 2 }, &mut recs);
        let bytes = own.encode_with(&key, &recs);
        own.commit(bytes, recs.clone());
        let (cbytes, kept) = own.compacted(&key);
        assert_eq!(kept.len(), 3, "create + rename terakhir + content terakhir");
        assert!(parse_log(&key, "a", &cbytes).max_seq == recs.last().unwrap().seq);
        let before = merge(&recs.iter().map(|r| Item { dev: "a".into(), rec: r.clone() }).collect::<Vec<_>>(), &names());
        let after = merge(&kept.iter().map(|r| Item { dev: "a".into(), rec: r.clone() }).collect::<Vec<_>>(), &names());
        assert_eq!(before.entries[0].name, after.entries[0].name);
        assert_eq!(before.entries[0].blob, after.entries[0].blob);
    }
}
