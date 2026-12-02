#!/bin/bash
# Build Windows d'inspecto depuis le Mac (compilation croisée mingw-w64).
# Prérequis, une fois : brew install mingw-w64 makensis
# Résultat : dist/windows/inspecto_vX.Y.Z_windows_setup.exe, installeur NSIS (les fichiers Mac
# de dist/ sont gardés). Non signé : Windows SmartScreen affichera un avertissement.

set -euo pipefail
cd "$(dirname "$0")"
finish() { CODE=$?; echo; [[ $CODE == 0 ]] || echo "*** BUILD FAILED: no installer to publish. ***"; read -r -p "Press Enter to close." _ || true; }
trap finish EXIT

VERSION="$(sed -n 's/.*"version" *: *"\([^"]*\)".*/\1/p' version.json | head -1)"
CARGO_VERSION="$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' Cargo.toml | head -1)"
[[ -n "$VERSION" && "$VERSION" == "$CARGO_VERSION" ]] || { echo "Version mismatch: version.json says \"$VERSION\", Cargo.toml says \"$CARGO_VERSION\"."; exit 1; }
FF="vendor/ffmpeg/win"
T="x86_64-pc-windows-gnu"
command -v cargo >/dev/null && command -v rustup >/dev/null || { echo "Rust (rustup) is not installed: https://rustup.rs"; exit 1; }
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
cp "$FF/LICENSE.txt" "$DIR/FFMPEG_LICENSE.txt"
makensis -V2 -DVERSION="$VERSION" -DSRC="$PWD/$DIR" -DOUTFILE="$PWD/$SETUP" \
  -DICON="$PWD/assets/icon/inspecto.ico" installer/windows/inspecto.nsi

# Contrôle d'intégrité : le même que celui que fait l'installeur au lancement sous Windows.
# Un installeur abîmé est supprimé : rien à publier.
echo "makensis $(makensis -VERSION)"
if command -v python3 >/dev/null; then
  python3 scripts/check_nsis.py "$SETUP" || { rm -f "$SETUP"; echo "The installer is damaged and was deleted."; exit 1; }
else
  echo "WARNING: python3 not found, installer integrity not checked."
fi
echo "Done: $SETUP"
