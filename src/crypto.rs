//! Lapisan kriptografi NEUN Vault.
//!
//! * KDF           : Argon2id (password -> KEK 32 byte)
//! * Master key    : 32 byte acak, dibungkus (wrap) dengan KEK memakai XChaCha20-Poly1305.
//!                   Dengan begitu password bisa diganti tanpa mengenkripsi ulang semua file.
//! * Sub-key       : BLAKE3 `derive_key` -> kunci terpisah untuk indeks dan untuk isi file.
//! * Isi file      : XChaCha20-Poly1305 mode STREAM (chunk 64 KiB, terautentikasi per chunk,
//!                   chunk terakhir ditandai sehingga pemotongan file terdeteksi).

use std::io::{self, Read, Write};

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::generic_array::GenericArray;
use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::aead::stream::{DecryptorBE32, EncryptorBE32};
use chacha20poly1305::aead::{Aead, OsRng, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

pub const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 24;
const STREAM_NONCE_LEN: usize = 19;
const CHUNK: usize = 64 * 1024;
const TAG_LEN: usize = 16;
const BLOB_MAGIC: &[u8; 4] = b"NVB1";

#[derive(Debug)]
pub enum CryptoError {
    /// Password salah atau data rusak/dimanipulasi (AEAD tidak bisa dibedakan).
    Authentication,
    Kdf(String),
    Format(&'static str),
    Io(io::Error),
}

impl std::fmt::Display for CryptoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CryptoError::Authentication => {
                write!(f, "Autentikasi gagal: password salah atau data rusak")
            }
            CryptoError::Kdf(e) => write!(f, "Gagal menurunkan kunci: {e}"),
            CryptoError::Format(e) => write!(f, "Format data tidak valid: {e}"),
            CryptoError::Io(e) => write!(f, "Kesalahan I/O: {e}"),
        }
    }
}

impl std::error::Error for CryptoError {}

impl From<io::Error> for CryptoError {
    fn from(e: io::Error) -> Self {
        CryptoError::Io(e)
    }
}

/// Kunci 32 byte yang otomatis dihapus dari memori saat di-drop.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct Key([u8; KEY_LEN]);

impl Key {
    pub fn random() -> Self {
        let mut k = [0u8; KEY_LEN];
        OsRng.fill_bytes(&mut k);
        Key(k)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn from_bytes(b: &[u8]) -> Option<Key> {
        let arr: [u8; KEY_LEN] = b.try_into().ok()?;
        Some(Key(arr))
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new(GenericArray::from_slice(&self.0))
    }

    /// Turunkan sub-key dengan konteks tertentu (domain separation).
    pub fn derive(&self, context: &str) -> Key {
        Key(blake3::derive_key(context, &self.0))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct KdfParams {
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}

impl Default for KdfParams {
    fn default() -> Self {
        // 64 MiB, 3 iterasi: kompromi yang wajar untuk desktop (~0,3-0,6 dtk).
        KdfParams { m_kib: 64 * 1024, t: 3, p: 1 }
    }
}

pub fn random_array<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    OsRng.fill_bytes(&mut b);
    b
}

/// Password -> Key Encryption Key (Argon2id).
pub fn derive_kek(password: &str, salt: &[u8], kdf: &KdfParams) -> Result<Key, CryptoError> {
    let params = Params::new(kdf.m_kib, kdf.t, kdf.p, Some(KEY_LEN))
        .map_err(|e| CryptoError::Kdf(e.to_string()))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut out = [0u8; KEY_LEN];
    argon
        .hash_password_into(password.as_bytes(), salt, &mut out)
        .map_err(|e| CryptoError::Kdf(e.to_string()))?;
    let key = Key(out);
    out.zeroize();
    Ok(key)
}

/// Enkripsi blok kecil: hasil = nonce(24) || ciphertext+tag.
pub fn seal(key: &Key, aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
    let nonce: [u8; NONCE_LEN] = random_array();
    let ct = key
        .cipher()
        .encrypt(GenericArray::from_slice(&nonce), Payload { msg: plaintext, aad })
        .expect("enkripsi AEAD tidak boleh gagal");
    let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    out
}

pub fn open(key: &Key, aad: &[u8], data: &[u8]) -> Result<Vec<u8>, CryptoError> {
    if data.len() < NONCE_LEN + TAG_LEN {
        return Err(CryptoError::Format("blok terlalu pendek"));
    }
    let (nonce, ct) = data.split_at(NONCE_LEN);
    key.cipher()
        .decrypt(GenericArray::from_slice(nonce), Payload { msg: ct, aad })
        .map_err(|_| CryptoError::Authentication)
}

/// Baca sampai buffer penuh atau EOF. Mengembalikan jumlah byte yang terbaca.
fn read_full<R: Read>(r: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// Enkripsi stream. `aad` mengikat blob ke ID entri-nya (mencegah penukaran blob).
/// `on_bytes` dipanggil dengan jumlah byte plaintext yang baru diproses; return `false` = batal.
pub fn encrypt_stream<R: Read, W: Write>(
    key: &Key,
    aad: &[u8],
    mut input: R,
    mut output: W,
    on_bytes: &mut dyn FnMut(u64) -> bool,
) -> Result<u64, CryptoError> {
    let nonce: [u8; STREAM_NONCE_LEN] = random_array();
    output.write_all(BLOB_MAGIC)?;
    output.write_all(&nonce)?;
    let mut enc = EncryptorBE32::from_aead(key.cipher(), GenericArray::from_slice(&nonce));

    let mut cur = vec![0u8; CHUNK];
    let mut next = vec![0u8; CHUNK];
    let mut cur_n = read_full(&mut input, &mut cur)?;
    let mut total = 0u64;
    loop {
        if cur_n < CHUNK {
            let ct = enc
                .encrypt_last(Payload { msg: &cur[..cur_n], aad })
                .map_err(|_| CryptoError::Authentication)?;
            output.write_all(&ct)?;
            total += cur_n as u64;
            on_bytes(cur_n as u64);
            break;
        }
        let next_n = read_full(&mut input, &mut next)?;
        if next_n == 0 {
            let ct = enc
                .encrypt_last(Payload { msg: &cur[..cur_n], aad })
                .map_err(|_| CryptoError::Authentication)?;
            output.write_all(&ct)?;
            total += cur_n as u64;
            on_bytes(cur_n as u64);
            break;
        }
        let ct = enc
            .encrypt_next(Payload { msg: &cur[..cur_n], aad })
            .map_err(|_| CryptoError::Authentication)?;
        output.write_all(&ct)?;
        total += cur_n as u64;
        if !on_bytes(cur_n as u64) {
            return Err(CryptoError::Io(io::Error::new(io::ErrorKind::Interrupted, "dibatalkan")));
        }
        std::mem::swap(&mut cur, &mut next);
        cur_n = next_n;
    }
    output.flush()?;
    cur.zeroize();
    next.zeroize();
    Ok(total)
}

pub fn decrypt_stream<R: Read, W: Write>(
    key: &Key,
    aad: &[u8],
    mut input: R,
    mut output: W,
    on_bytes: &mut dyn FnMut(u64) -> bool,
) -> Result<u64, CryptoError> {
    let mut magic = [0u8; 4];
    let mut nonce = [0u8; STREAM_NONCE_LEN];
    input
        .read_exact(&mut magic)
        .map_err(|_| CryptoError::Format("header blob hilang"))?;
    if &magic != BLOB_MAGIC {
        return Err(CryptoError::Format("magic blob salah"));
    }
    input
        .read_exact(&mut nonce)
        .map_err(|_| CryptoError::Format("header blob terpotong"))?;
    let mut dec = DecryptorBE32::from_aead(key.cipher(), GenericArray::from_slice(&nonce));

    let full = CHUNK + TAG_LEN;
    let mut cur = vec![0u8; full];
    let mut next = vec![0u8; full];
    let mut cur_n = read_full(&mut input, &mut cur)?;
    let mut total = 0u64;
    loop {
        let is_last = if cur_n < full {
            true
        } else {
            // Intip chunk berikutnya untuk mengetahui apakah ini chunk terakhir.
            let n = read_full(&mut input, &mut next)?;
            if n == 0 {
                true
            } else {
                let pt = dec
                    .decrypt_next(Payload { msg: &cur[..cur_n], aad })
                    .map_err(|_| CryptoError::Authentication)?;
                output.write_all(&pt)?;
                total += pt.len() as u64;
                if !on_bytes(pt.len() as u64) {
                    return Err(CryptoError::Io(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "dibatalkan",
                    )));
                }
                std::mem::swap(&mut cur, &mut next);
                cur_n = n;
                false
            }
        };
        if is_last {
            if cur_n < TAG_LEN {
                return Err(CryptoError::Format("blob terpotong"));
            }
            let pt = dec
                .decrypt_last(Payload { msg: &cur[..cur_n], aad })
                .map_err(|_| CryptoError::Authentication)?;
            output.write_all(&pt)?;
            total += pt.len() as u64;
            on_bytes(pt.len() as u64);
            break;
        }
    }
    output.flush()?;
    cur.zeroize();
    next.zeroize();
    Ok(total)
}

/// Ukuran file blob terenkripsi untuk isi `plain` byte (dipakai mendeteksi blob yang belum selesai sinkron).
pub fn encrypted_len(plain: u64) -> u64 {
    let chunks = plain.div_ceil(CHUNK as u64).max(1);
    4 + STREAM_NONCE_LEN as u64 + plain + chunks * TAG_LEN as u64
}

pub fn hex_encode(b: &[u8]) -> String {
    const H: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(b.len() * 2);
    for &x in b {
        s.push(H[(x >> 4) as usize] as char);
        s.push(H[(x & 15) as usize] as char);
    }
    s
}

pub fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    let v = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    };
    s.as_bytes()
        .chunks(2)
        .map(|p| Some(v(p[0])? << 4 | v(p[1])?))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn roundtrip(len: usize) {
        let key = Key::random();
        let data: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
        let mut enc = Vec::new();
        encrypt_stream(&key, b"id1", Cursor::new(&data), &mut enc, &mut |_| true).unwrap();
        let mut dec = Vec::new();
        decrypt_stream(&key, b"id1", Cursor::new(&enc), &mut dec, &mut |_| true).unwrap();
        assert_eq!(data, dec, "len={len}");
    }

    #[test]
    fn encrypted_len_matches_real_output() {
        let key = Key::random();
        for len in [0usize, 1, CHUNK - 1, CHUNK, CHUNK + 1, 3 * CHUNK, 3 * CHUNK + 7] {
            let mut enc = Vec::new();
            encrypt_stream(&key, b"x", Cursor::new(vec![1u8; len]), &mut enc, &mut |_| true).unwrap();
            assert_eq!(enc.len() as u64, encrypted_len(len as u64), "len={len}");
        }
    }

    #[test]
    fn stream_roundtrip_edge_sizes() {
        for len in [0, 1, 100, CHUNK - 1, CHUNK, CHUNK + 1, 2 * CHUNK, 2 * CHUNK + 5, 5 * CHUNK] {
            roundtrip(len);
        }
    }

    #[test]
    fn stream_detects_tamper_truncation_and_wrong_aad() {
        let key = Key::random();
        let data = vec![7u8; CHUNK * 3 + 10];
        let mut enc = Vec::new();
        encrypt_stream(&key, b"a", Cursor::new(&data), &mut enc, &mut |_| true).unwrap();

        // bit-flip
        let mut t = enc.clone();
        t[100] ^= 1;
        assert!(decrypt_stream(&key, b"a", Cursor::new(&t), &mut Vec::new(), &mut |_| true).is_err());
        // pemotongan tepat di batas chunk
        let cut = 4 + STREAM_NONCE_LEN + 2 * (CHUNK + TAG_LEN);
        assert!(decrypt_stream(&key, b"a", Cursor::new(&enc[..cut]), &mut Vec::new(), &mut |_| true).is_err());
        // AAD (id) berbeda -> blob tidak bisa ditukar
        assert!(decrypt_stream(&key, b"b", Cursor::new(&enc), &mut Vec::new(), &mut |_| true).is_err());
        // kunci salah
        let other = Key::random();
        assert!(decrypt_stream(&other, b"a", Cursor::new(&enc), &mut Vec::new(), &mut |_| true).is_err());
    }

    #[test]
    fn seal_open_and_wrong_key() {
        let k = Key::random();
        let ct = seal(&k, b"x", b"rahasia");
        assert_eq!(open(&k, b"x", &ct).unwrap(), b"rahasia");
        assert!(open(&Key::random(), b"x", &ct).is_err());
        assert!(open(&k, b"y", &ct).is_err());
    }

    #[test]
    fn hex_roundtrip() {
        let b = random_array::<16>();
        assert_eq!(hex_decode(&hex_encode(&b)).unwrap(), b);
        assert!(hex_decode("abc").is_none());
    }
}
