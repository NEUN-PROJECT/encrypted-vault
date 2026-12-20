# Desain sinkronisasi NEUN Vault (format v2)

## Prinsip
1. Setiap file di `meta/` ditulis oleh **satu** perangkat saja → layanan sinkron tidak pernah melihat dua penulis pada satu file.
2. Blob (`blobs/<id>.nvb`) **immutable**: ubah isi = blob baru dengan ID baru.
3. Keadaan akhir = hasil penggabungan deterministik semua log; dua perangkat dengan log yang sama selalu melihat pohon yang sama.

## Log perangkat (`meta/<id-perangkat>.nvl`)
`"NVL2"` lalu bingkai: `u32 panjang | u64 seq | XChaCha20-Poly1305(rekaman)`. AAD = `neunvault/log/v2 ‖ id-perangkat ‖ seq`
(file yang disalin ke nama lain, atau bingkai yang dipindah/diulang, ditolak). Bingkai pertama = header (nama perangkat, terenkripsi).
Pembacaan berhenti di bingkai pertama yang tidak lengkap/tidak sah dan menandai log "parsial" — bagian valid tetap dipakai.
Penulisan: seluruh file ditulis atomik (tmp + rename; SAF: tmp, hapus, rename; pembaca memakai `.wtmp` bila terputus di tengah).
Pemadatan (> 4000 rekaman): hanya operasi terbaru per (id, register) milik perangkat sendiri yang dipertahankan; `seq` tidak pernah dipakai ulang.

## Operasi
`Create{kind,parent,name,created}`, `Rename`, `Move`, `Content{blob,size,base,modified}`, `Delete`. Cap waktu `(wall_ms, counter)` HLC;
urutan total memakai `(HLC, id-perangkat)`.

## Penggabungan
- Register `name`, `parent`: last-writer-wins.
- **Hapus vs ubah**: item terhapus bila ada `Delete` dan tidak ada `Content` yang lebih baru. Rename/Move setelah hapus tidak membangkitkan; edit **isi** yang lebih baru membangkitkan (data tidak hilang).
- **Konflik isi**: tiap `Content` menyimpan `base` (blob yang dilihat saat mengedit). "Kepala" = blob yang bukan `base` operasi lain. Bila ada >1 kepala → yang HLC-nya terbaru menang; sisanya menjadi item turunan dengan ID deterministik
  `blake3(id‖blob)`, bernama `nama (konflik <perangkat> <YYYY-MM-DD>).ext`. Item turunan bisa diganti nama/dipindah/dihapus seperti biasa; menghapusnya membebaskan blob.
- Anak dari folder yang terhapus/hilang dipindah ke root (tidak hilang). Siklus akibat pemindahan bersamaan diputus deterministik. Nama kembar di satu folder diberi sufiks ` (2)`.
- Operasi untuk item yang pembuatannya belum tiba (`orphan_ops`) disimpan dan diterapkan nanti.

## Blob belum tiba
Ukuran terenkripsi dapat dihitung dari ukuran asli (`crypto::encrypted_len`). Blob yang tidak ada atau ukurannya berbeda → item `pending` (tampil "menunggu sinkronisasi"); membuka ditolak dengan pesan jelas; otomatis normal setelah blob utuh.

## Pembersihan blob (GC)
Hanya jika semua log terbaca utuh dan tidak ada operasi yatim. Blob yang dirujuk operasi tetapi sudah tidak hidup: dibuang setelah 24 jam (berdasarkan waktu ubah file). Blob yang tidak dirujuk log mana pun (impor yang lognya belum tiba): 7 hari. File `.part` lama: 24 jam.

## Deteksi rollback
Lokal: `state/<vault_id>.json` = seq tertinggi per perangkat. Peringatan bila log perangkat terbaca lebih rendah daripada yang pernah terlihat, atau log yang pernah terlihat hilang. Bisa positif-palsu saat sinkronisasi setengah jalan; pesan menjelaskannya.

## Migrasi v1 → v2
Saat dibuka: indeks lama dibaca, `vault.hdr`/`vault.idx(.bak)` disalin ke `legacy/`, header ditulis ulang (v2, `vault_id` baru), seluruh pohon ditulis sebagai operasi dengan cap waktu deterministik (dua perangkat yang memigrasi bersamaan tidak menggandakan item). Blob lama tetap dipakai (ID blob = ID item lama).
