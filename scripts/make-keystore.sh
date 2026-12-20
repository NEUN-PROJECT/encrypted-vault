#!/usr/bin/env bash
# Membuat keystore untuk menandatangani APK, dan mencetak nilai untuk GitHub Secrets.
set -euo pipefail
OUT="${1:-neun-release.jks}"
ALIAS="${ALIAS:-neun}"
[ -e "$OUT" ] && { echo "$OUT sudah ada; hapus dulu bila ingin membuat ulang."; exit 1; }
read -r -s -p "Password keystore (min 8 karakter): " PW; echo
keytool -genkeypair -v -keystore "$OUT" -alias "$ALIAS" -keyalg RSA -keysize 4096 -validity 10000 \
  -storepass "$PW" -keypass "$PW"
echo
echo "Tambahkan di GitHub: Settings > Secrets and variables > Actions > New repository secret"
echo "  ANDROID_KEYSTORE_BASE64   = $(base64 -w0 "$OUT" | cut -c1-24)...  (isi penuh: base64 -w0 $OUT)"
echo "  ANDROID_KEYSTORE_PASSWORD = (password di atas)"
echo "  ANDROID_KEY_ALIAS         = $ALIAS"
echo "  ANDROID_KEY_PASSWORD      = (sama dengan password di atas)"
echo "SIMPAN $OUT dan password di tempat aman. Bila hilang, pembaruan aplikasi tidak bisa ditandatangani dengan kunci yang sama."
