#!/usr/bin/env bash
# Build Linux: binary tunggal, .deb, dan AppImage. Jalankan dari akar proyek.
#   scripts/build-linux.sh              # x86_64
#   TARGET=aarch64-unknown-linux-gnu scripts/build-linux.sh   # butuh `cross` atau toolchain aarch64
set -euo pipefail
cd "$(dirname "$0")/.."

TARGET="${TARGET:-x86_64-unknown-linux-gnu}"
case "$TARGET" in
  x86_64-*)  ARCH=x86_64;  APPIMG_ARCH=x86_64 ;;
  aarch64-*) ARCH=aarch64; APPIMG_ARCH=aarch64 ;;
  *) echo "Target tidak didukung: $TARGET" >&2; exit 1 ;;
esac
VERSION="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
OUT="dist"; mkdir -p "$OUT"

echo ">> Build release ($TARGET)"
if [ "$ARCH" = "aarch64" ] && [ "$(uname -m)" != "aarch64" ]; then
  command -v cross >/dev/null || { echo "Instal dulu: cargo install cross"; exit 1; }
  cross build --release --target "$TARGET"
else
  rustup target add "$TARGET" >/dev/null 2>&1 || true
  cargo build --release --target "$TARGET"
fi
BIN="target/$TARGET/release/neun-vault"
cp "$BIN" "$OUT/neun-vault-$VERSION-linux-$ARCH"
chmod +x "$OUT/neun-vault-$VERSION-linux-$ARCH"

echo ">> AppImage"
APPDIR="$(mktemp -d)/NeunVault.AppDir"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/256x256/apps"
cp "$BIN" "$APPDIR/usr/bin/neun-vault"
cp packaging/linux/neun-vault.desktop "$APPDIR/usr/share/applications/"
cp packaging/linux/neun-vault.desktop "$APPDIR/neun-vault.desktop"
cp assets/icon.png "$APPDIR/neun-vault.png"
cp assets/icon.png "$APPDIR/usr/share/icons/hicolor/256x256/apps/neun-vault.png"
cat > "$APPDIR/AppRun" <<'RUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/neun-vault" "$@"
RUN
chmod +x "$APPDIR/AppRun"
TOOL="${APPIMAGETOOL:-}"
if [ -z "$TOOL" ]; then
  TOOL="$OUT/appimagetool-$APPIMG_ARCH.AppImage"
  [ -x "$TOOL" ] || { curl -fsSL -o "$TOOL" "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$APPIMG_ARCH.AppImage" && chmod +x "$TOOL"; }
fi
ARCH="$APPIMG_ARCH" "$TOOL" --appimage-extract-and-run "$APPDIR" "$OUT/NEUN-Vault-$VERSION-$ARCH.AppImage"

echo ">> .deb"
if [ "$ARCH" = "x86_64" ]; then
  command -v cargo-deb >/dev/null || cargo install cargo-deb --locked
  cargo deb --no-build --target "$TARGET" --output "$OUT/neun-vault_${VERSION}_amd64.deb" || echo "(lewati .deb)"
fi
echo "Selesai. Hasil di $OUT/"
ls -la "$OUT"
