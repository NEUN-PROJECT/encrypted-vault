
### Linux
```bash
sudo apt install build-essential pkg-config libxkbcommon-dev libwayland-dev libgl1-mesa-dev libx11-dev
cargo test
scripts/build-linux.sh        # binary + AppImage + .deb di dist/   (TARGET=aarch64-unknown-linux-gnu untuk ARM)
```

### Windows (PowerShell)
Pasang Rust (`x86_64-pc-windows-msvc`), Visual Studio Build Tools (beban kerja C++), dan [Inno Setup 6](https://jrsoftware.org/isinfo.php).
```powershell
cargo test
.\scripts\build-windows.ps1   # dist\neun-vault-*.exe, *-portable.zip, neun-vault-setup-*.exe
```

### Android (APK)
Alur build memakai **cargo-ndk + Gradle**, bukan cargo-apk/xbuild. Alasannya: Storage Access Framework dan FileProvider butuh
kelas Java kecil (`SafBridge`, `MainActivity`, ±250 baris) dan `onActivityResult`; cargo-apk tidak mengompilasi Java.
Semua logika tetap di Rust.

Prasyarat:
1. JDK 17.
2. Android SDK (command-line tools atau Android Studio). Pasang paket: `platform-tools`, `platforms;android-36`, `build-tools;36.0.0`, `ndk;27.2.12479018`.
3. Variabel lingkungan:
   ```bash
   export ANDROID_HOME=$HOME/Android/Sdk
   export ANDROID_NDK_HOME=$ANDROID_HOME/ndk/27.2.12479018
   ```
4. Rust + `cargo install cargo-ndk --locked`; Gradle 8.11+ (atau jalankan `gradle wrapper` di folder `android/` sekali).

Build:
```bash
scripts/build-android.sh        # Windows: .\scripts\build-android.ps1
```
Hasil: `dist/neun-vault-<versi>-android[-unsigned].apk`. minSdk 26; targetSdk/compileSdk diatur di `android/gradle.properties`
(`neun.targetSdk`) — sesuaikan dengan API terbaru saat Anda membangun.

#### Membuat keystore (tanda tangan APK)
```bash
scripts/make-keystore.sh neun-release.jks
```
Simpan `.jks` dan password di tempat aman (hilang = tidak bisa merilis pembaruan dengan kunci yang sama). Untuk build lokal bertanda tangan:
```bash
export KEYSTORE_PATH=$PWD/neun-release.jks KEYSTORE_PASSWORD=… KEY_ALIAS=neun KEY_PASSWORD=…
scripts/build-android.sh
```

## CI (GitHub Actions)

`.github/workflows/build.yml` menjalankan `cargo test` di Linux dan Windows, lalu membangun dan mengunggah artifact:

| Artifact | Isi |
|---|---|
| `windows-x64` | `neun-vault-*-windows-x64.exe`, `*-portable.zip`, `neun-vault-setup-*.exe` |
| `linux-x86_64` | binary tunggal |
| `linux-appimage-deb` | `NEUN-Vault-*-x86_64.AppImage`, `.deb` |
| `linux-aarch64` | binary tunggal ARM64 |
| `android-apk` | APK release |

Secrets untuk penandatanganan APK (Settings → Secrets and variables → Actions): `ANDROID_KEYSTORE_BASE64`
(`base64 -w0 neun-release.jks`), `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, `ANDROID_KEY_PASSWORD`.
Tanpa secret itu APK dibuat **tanpa tanda tangan** (CI memberi peringatan). Tag `v*` otomatis membuat GitHub Release.

## Keamanan: batasan yang perlu Anda tahu

- Folder brankas tidak berisi plaintext: nama file/folder, struktur, nama perangkat, dan isi semuanya terenkripsi; nama file di disk berupa ID acak. Yang **terlihat** oleh layanan sinkron: ukuran dan waktu ubah file, jumlah file, jumlah dan ukuran log tiap perangkat, serta ID acak perangkat.
- File yang Anda **buka** didekripsi ke folder lokal perangkat (bukan folder brankas) dan dihapus saat brankas dikunci/aplikasi keluar. Penimpaan sebelum hapus hanya upaya terbaik (tidak menjamin pada SSD/flash).
- Menghapus file di brankas = tombstone; blob lama dibuang oleh GC setelah masa tenggang (1 hari untuk blob tergantikan, 7 hari untuk blob yatim) dan hanya bila semua log terbaca utuh. Blob terenkripsi sehingga tetap aman selama itu.
- Mengganti password hanya menulis ulang `vault.hdr`. Perangkat lain yang masih terbuka tetap berjalan; saat dibuka ulang ia membutuhkan password baru. Jangan ganti password di dua perangkat bersamaan.
- Pelaku yang dapat menulis ke folder sinkron bisa menghapus/memotong log atau memulihkan versi lama (tidak bisa membaca/memalsukan isi). Itu yang dideteksi sebagai peringatan rollback/log hilang, bukan dicegah.
- Android: `FLAG_SECURE` (tanpa screenshot/pratinjau Recent), kunci otomatis saat ke background, `allowBackup=false`, tanpa izin internet. Saat Anda membuka file di aplikasi lain, brankas baru dikunci setelah Anda kembali ke NEUN Vault, dan salinan sementara bisa dibaca aplikasi penampil itu.

## Status pengujian (jujur)

Diuji otomatis (`cargo test`, 31 tes, lulus di Linux): kripto, Storage, merge/log/kompaksi, penggabungan dua perangkat offline,
konflik edit isi, hapus vs ubah, log parsial/terpotong/sampah, blob belum tiba, rollback, migrasi v1→v2, GC, tidak ada plaintext di folder brankas,
alur impor→ekspor→buka lewat `Storage`.

**Belum diuji di lingkungan pengembangan ini** — wajib diuji manual sebelum dipakai untuk data penting (langkah di [`docs/UJI-MANUAL.md`](docs/UJI-MANUAL.md)):

- Build Windows asli (MSVC), installer Inno Setup, ikon; hanya di-*type-check* untuk target `x86_64-pc-windows-gnu`.
- AppImage/.deb dan build aarch64 (hanya lewat CI).
- **Seluruh Android**: kode Rust Android hanya lolos `cargo check --target aarch64-linux-android`; kelas Java, Gradle, manifest, FileProvider,
  `SafStorage` (JNI/SAF), pemilih dokumen, keyboard layar, tombol kembali, dan kunci otomatis **belum pernah dijalankan/dikompilasi**.
  Kompatibilitas versi `games-activity` (2.0.2) dengan `android-activity` 0.6 dan versi AGP/Gradle/SDK perlu diverifikasi saat CI pertama.
- Perilaku provider cloud tertentu lewat SAF (Google Drive/OneDrive di Android) — beberapa provider tidak mendukung rename/penulisan `wt`.
  Rekomendasi paling aman di Android: Syncthing atau folder penyimpanan lokal yang disinkronkan.
- Waktu Argon2id (64 MiB) di perangkat Android menengah: aplikasi mengukur dan memberi tahu bila >4 detik, tetapi parameter tidak diturunkan (agar brankas kompatibel lintas perangkat).
