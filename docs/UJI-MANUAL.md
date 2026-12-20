# Uji manual (hal yang tidak bisa diuji otomatis)

Siapkan: 1 PC Windows, 1 PC/VM Linux (opsional), 1 ponsel Android (Android 8+), dan satu layanan sinkron (disarankan Syncthing untuk uji pertama).

## A. Kriteria selesai
1. **Windows → Android.** Windows: pasang NEUN Vault, pilih folder di dalam folder Syncthing, buat brankas (password ≥ 8), impor 3 file + 1 folder bersarang. Tunggu sinkron. Android: pasang APK, **Pilih folder…** → pilih folder Syncthing yang sama, masukkan password yang sama. ✔ Isi (nama, struktur, ukuran) sama; membuka file gambar/PDF berhasil.
2. **Tambah/ubah/hapus/pindah.** Di satu perangkat: tambah file, ganti nama, pindahkan ke folder lain, hapus satu. Tunggu sinkron. ✔ Muncul di perangkat lain (desktop otomatis; Android: buka ulang aplikasi atau tombol Segarkan).
3. **Offline bersamaan.** Putuskan sinkron di kedua perangkat. Edit **isi** file yang sama di keduanya (buka → ubah → simpan/kunci), tambah file berbeda di masing-masing, ganti nama folder yang sama berbeda. Sambungkan lagi. ✔ Tidak ada file hilang; ada `nama (konflik <perangkat> <tanggal>).ext`; kedua perangkat menampilkan pohon yang sama.
4. **Tidak ada plaintext.** Periksa folder brankas (semua subfolder) dengan penjelajah file: ✔ hanya `vault.hdr`, `meta/*.nvl`, `blobs/*.nvb` (+ `legacy/` bila migrasi); tidak ada nama asli. Buka sebuah file lalu periksa lagi: ✔ tidak ada file baru di folder brankas; file sementara ada di folder lokal (lihat README) dan hilang setelah dikunci.
5. **CI.** Jalankan workflow; ✔ artifact APK, `.exe`, installer, zip portabel, binary Linux, AppImage, `.deb` tersedia dan bisa dijalankan.

## B. Android khusus
- Pilih folder brankas lewat SAF; tutup paksa aplikasi, buka lagi: ✔ lokasi diingat tanpa memilih ulang (izin persisten).
- Cabut izin folder (Pengaturan Android) lalu buka: ✔ pesan "Izin ke folder brankas hilang", bukan crash.
- Impor multi-pilih lewat **Tambah → Tambah file…**; ekspor via memilih item (tekan lama) → ikon Ekspor → pilih folder.
- Tekan lama = mode pilih; tombol kembali Android: keluar mode pilih → tutup pencarian → naik folder.
- Keyboard layar muncul di kolom password dan pencarian (risiko terbesar di GameActivity; bila tidak muncul, laporkan).
- Ke Recent apps: ✔ pratinjau kosong; screenshot diblokir.
- Tekan Home saat terbuka, kembali: ✔ brankas terkunci. Buka file ke aplikasi lain, kembali: ✔ terkunci dan salinan sementara terhapus.
- Putar layar / mode terpisah: tata letak tetap benar.
- Ukur waktu "Buka brankas" di perangkat menengah (Argon2id 64 MiB); catat bila > 4 dtk.

## C. Ketahanan sinkronisasi
- Matikan Syncthing di tengah menyalin brankas besar, buka aplikasi: ✔ item "menunggu sinkronisasi", tidak crash; setelah selesai, tombol Segarkan menormalkan.
- Salin versi lama folder `meta/` ke atas yang baru: ✔ peringatan rollback di Status sinkronisasi.
- Pada layanan cloud (Drive/OneDrive/Dropbox): ulangi A1–A3. Catat bila ada file `*.wtmp` tersisa atau "conflicted copy".

## D. Windows
- Jalankan installer; ✔ ikon, pintasan, uninstall. Zip portabel: ✔ berjalan dari folder mana pun; data lokal di `NeunVaultData`.
- Seret-lepas file/folder ke jendela: ✔ terimpor.
