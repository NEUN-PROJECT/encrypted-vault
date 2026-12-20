# Build APK di Windows (PowerShell). Prasyarat sama dengan build-android.sh.
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")
if (-not $env:ANDROID_NDK_HOME) { throw "Set ANDROID_NDK_HOME ke folder NDK" }
$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"(.+)"' | Select-Object -First 1).Matches.Groups[1].Value
$env:VERSION_NAME = $version
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
if (-not (Get-Command cargo-ndk -ErrorAction SilentlyContinue)) { cargo install cargo-ndk --locked }
Remove-Item android\app\src\main\jniLibs -Recurse -Force -ErrorAction SilentlyContinue
cargo ndk --platform 26 -t arm64-v8a -t armeabi-v7a -t x86_64 -o android\app\src\main\jniLibs build --release --lib
Push-Location android
if (Test-Path .\gradlew.bat) { .\gradlew.bat --no-daemon assembleRelease } else { gradle --no-daemon assembleRelease }
Pop-Location
New-Item -ItemType Directory -Force dist | Out-Null
$apk = Get-ChildItem android\app\build\outputs\apk\release\*.apk | Select-Object -First 1
$name = if ($env:KEYSTORE_PATH) { "neun-vault-$version-android.apk" } else { "neun-vault-$version-android-unsigned.apk" }
Copy-Item $apk.FullName "dist\$name"
Get-ChildItem dist
