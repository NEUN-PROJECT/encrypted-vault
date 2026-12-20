#!/usr/bin/env bash
# Build APK Android. Prasyarat (lihat README): JDK 17, Android SDK + NDK, rustup, cargo-ndk, Gradle 8.11+.
#   export ANDROID_HOME=$HOME/Android/Sdk
#   export ANDROID_NDK_HOME=$ANDROID_HOME/ndk/<versi>
# Untuk APK rilis bertanda tangan, set: KEYSTORE_PATH KEYSTORE_PASSWORD KEY_ALIAS KEY_PASSWORD
set -euo pipefail
cd "$(dirname "$0")/.."
: "${ANDROID_NDK_HOME:?Set ANDROID_NDK_HOME ke folder NDK}"
VERSION="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
export VERSION_NAME="$VERSION"

rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
command -v cargo-ndk >/dev/null || cargo install cargo-ndk --locked

echo ">> Kompilasi library Rust (.so)"
JNI=android/app/src/main/jniLibs
rm -rf "$JNI"
cargo ndk --platform 26 -t arm64-v8a -t armeabi-v7a -t x86_64 -o "$JNI" build --release --lib

echo ">> Gradle"
GRADLE=gradle
[ -x android/gradlew ] && GRADLE=./gradlew
( cd android && $GRADLE --no-daemon assembleRelease )

mkdir -p dist
APK="$(ls android/app/build/outputs/apk/release/*.apk | head -1)"
if [ -z "${KEYSTORE_PATH:-}" ]; then
  echo "PERINGATAN: KEYSTORE_PATH tidak di-set, APK TIDAK ditandatangani (tidak bisa dipasang sebelum ditandatangani)."
  cp "$APK" "dist/neun-vault-$VERSION-android-unsigned.apk"
else
  cp "$APK" "dist/neun-vault-$VERSION-android.apk"
fi
ls -la dist
