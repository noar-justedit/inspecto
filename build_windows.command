#!/bin/bash
# Build Windows d'inspecto depuis le Mac (compilation croisée mingw-w64).
# Prérequis, une fois : brew install mingw-w64 makensis
# Résultat : dist/windows/inspecto_vX.Y.Z_windows_setup.exe, installeur NSIS (les fichiers Mac
# de dist/ sont gardés). Non signé : Windows SmartScreen affichera un avertissement.

set -euo pipefail
cd "$(dirname "$0")"
finish() { echo; read -r -p "Press Enter to close." _ || true; }
trap finish EXIT

VERSION="$(sed -n 's/.*"version" *: *"\([^"]*\)".*/\1/p' version.json | head -1)"
FF="vendor/ffmpeg/win"
T="x86_64-pc-windows-gnu"
command -v cargo >/dev/null || { echo "Rust is not installed: https://rustup.rs"; exit 1; }
command -v x86_64-w64-mingw32-gcc >/dev/null || { echo "mingw-w64 missing: brew install mingw-w64"; exit 1; }
command -v makensis >/dev/null || { echo "NSIS missing: brew install makensis"; exit 1; }
# FFmpeg : téléchargé au premier build, réutilisé ensuite.
scripts/fetch_ffmpeg.sh win

rustup target add "$T" >/dev/null
RUSTFLAGS="-C target-feature=+crt-static" \
CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
  cargo build --release --target "$T" -p inspecto-gui -p inspecto-cli

OUT="dist/windows"
DIR="$OUT/inspecto"
SETUP="$OUT/inspecto_v${VERSION}_windows_setup.exe"
mkdir -p "$OUT"
rm -rf "$DIR" "$OUT"/inspecto_v*_windows.zip "$OUT"/inspecto_v*_windows_setup.exe
mkdir -p "$DIR"
cp "target/$T/release/inspecto-app.exe" "$DIR/inspecto.exe"
cp "target/$T/release/inspecto.exe" "$DIR/inspecto-cli.exe"
cp "$FF/ffmpeg.exe" "$FF/ffprobe.exe" THIRD_PARTY_NOTICES.md "$DIR/"
if [[ -f "$FF/LICENSE.txt" ]]; then cp "$FF/LICENSE.txt" "$DIR/FFMPEG_LICENSE.txt"; fi
makensis -V2 -DVERSION="$VERSION" -DSRC="$PWD/$DIR" -DOUTFILE="$PWD/$SETUP" \
  -DICON="$PWD/assets/icon/inspecto.ico" installer/windows/inspecto.nsi
echo "Done: $SETUP"
