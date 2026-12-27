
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

  Kompatibilitas versi `games-activity` (2.0.2) dengan `android-activity` 0.6 dan versi AGP/Gradle/SDK perlu diverifikasi saat CI pertama.
- Perilaku provider cloud tertentu lewat SAF (Google Drive/OneDrive di Android) — beberapa provider tidak mendukung rename/penulisan `wt`.
  Rekomendasi paling aman di Android: Syncthing atau folder penyimpanan lokal yang disinkronkan.
- Waktu Argon2id (64 MiB) di perangkat Android menengah: aplikasi mengukur dan memberi tahu bila >4 detik, tetapi parameter tidak diturunkan (agar brankas kompatibel lintas perangkat).
