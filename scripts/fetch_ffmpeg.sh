#!/bin/bash
# Prépare FFmpeg (ffmpeg + ffprobe) embarqué dans inspecto, en LGPL :
#  - mac : compilé depuis les sources officielles, universel (Apple Silicon + Intel), ~15 min ;
#  - win : build LGPL statique de BtbN (GitHub), téléchargé.
# Usage : scripts/fetch_ffmpeg.sh mac|win [...]. Appelé par build_mac.command et
# build_windows.command ; ne refait rien si FFmpeg est déjà là (FORCE=1 pour refaire).

set -euo pipefail
cd "$(dirname "$0")/.."
ROOT="$(pwd)"

FFMPEG_VERSION="8.1"
WIN_ZIP="ffmpeg-n${FFMPEG_VERSION}-latest-win64-lgpl-${FFMPEG_VERSION}.zip"
WIN_URL="https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/${WIN_ZIP}"

WANT_MAC=0; WANT_WIN=0
for P in "$@"; do
  case "$P" in mac) WANT_MAC=1 ;; win) WANT_WIN=1 ;; *) echo "Unknown platform: $P (mac or win)"; exit 1 ;; esac
done
[[ $WANT_MAC == 1 || $WANT_WIN == 1 ]] || { echo "Usage: $0 mac|win [...]"; exit 1; }

mkdir -p vendor/ffmpeg/mac vendor/ffmpeg/win
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# ---------- macOS ----------
if [[ $WANT_MAC == 1 ]]; then
  [[ "$(uname)" == "Darwin" ]] || { echo "The macOS FFmpeg can only be built on a Mac."; exit 1; }
  if [[ -x vendor/ffmpeg/mac/ffmpeg && -x vendor/ffmpeg/mac/ffprobe && "${FORCE:-0}" != "1" ]]; then
    echo "macOS FFmpeg already present (FORCE=1 to rebuild)."
  else
    command -v clang >/dev/null || { echo "Xcode command line tools missing: xcode-select --install"; exit 1; }
    TARBALL="vendor/ffmpeg-${FFMPEG_VERSION}.tar.xz"
    if [[ ! -f "$TARBALL" ]]; then
      echo "Downloading FFmpeg ${FFMPEG_VERSION} source..."
      curl -fL --progress-bar -o "$TARBALL" "https://ffmpeg.org/releases/ffmpeg-${FFMPEG_VERSION}.tar.xz"
    fi
    for ARCH in arm64 x86_64; do
      echo "Building FFmpeg for ${ARCH}..."
      SRC="$WORK/src-$ARCH"
      mkdir -p "$SRC" && tar xf "$TARBALL" -C "$SRC" --strip-components 1
      EXTRA=()
      # L'assembleur x86 demande nasm ; sans lui, build plus lent mais correct.
      if [[ "$ARCH" == "x86_64" ]] && ! command -v nasm >/dev/null; then EXTRA+=(--disable-x86asm); fi
      ( cd "$SRC" && ./configure \
          --arch="$ARCH" --cc="clang -arch $ARCH" --enable-cross-compile \
          --extra-cflags="-mmacosx-version-min=11.0" --extra-ldflags="-mmacosx-version-min=11.0" \
          --disable-gpl --disable-nonfree --disable-autodetect --enable-zlib \
          --enable-static --disable-shared --disable-doc --disable-ffplay --disable-network \
          --disable-debug ${EXTRA[@]+"${EXTRA[@]}"} >/dev/null \
        && make -j"$(sysctl -n hw.ncpu)" ffmpeg ffprobe >/dev/null )
    done
    for B in ffmpeg ffprobe; do
      lipo -create -output "vendor/ffmpeg/mac/$B" "$WORK/src-arm64/$B" "$WORK/src-x86_64/$B"
      chmod +x "vendor/ffmpeg/mac/$B"
    done
    cp "$WORK/src-arm64/COPYING.LGPLv2.1" vendor/ffmpeg/mac/LICENSE.txt
    echo "macOS FFmpeg ready: $(vendor/ffmpeg/mac/ffmpeg -version | head -1)"
  fi
fi

# ---------- Windows ----------
if [[ $WANT_WIN != 1 ]]; then
  :
elif [[ -f vendor/ffmpeg/win/ffmpeg.exe && -f vendor/ffmpeg/win/ffprobe.exe && "${FORCE:-0}" != "1" ]]; then
  echo "Windows FFmpeg already present (FORCE=1 to download again)."
else
  echo "Downloading ${WIN_ZIP}..."
  curl -fL --progress-bar -o "$WORK/win.zip" "$WIN_URL"
  unzip -q "$WORK/win.zip" -d "$WORK/win"
  D="$(find "$WORK/win" -maxdepth 1 -mindepth 1 -type d | head -1)"
  cp "$D/bin/ffmpeg.exe" "$D/bin/ffprobe.exe" vendor/ffmpeg/win/
  cp "$D/LICENSE.txt" vendor/ffmpeg/win/LICENSE.txt 2>/dev/null || true
  echo "Windows FFmpeg ready."
fi
