#!/bin/bash
# Prépare FFmpeg (ffmpeg + ffprobe) embarqué dans inspecto, en LGPL :
#  - mac : compilé depuis les sources officielles, universel (Apple Silicon + Intel), ~15 min ;
#  - win : build LGPL statique de BtbN (GitHub), téléchargé. Le build est fixé : une version
#    datée précise, vérifiée par son empreinte SHA-256 (un fichier différent est refusé).
# Usage : scripts/fetch_ffmpeg.sh mac|win [...]. Appelé par build_mac.command et
# build_windows.command ; ne refait rien si le FFmpeg déjà là est celui demandé ici.
#
# Changer de FFmpeg Windows : choisir une version datée sur
# https://github.com/BtbN/FFmpeg-Builds/releases (les builds de fin de mois sont gardés deux
# ans), puis mettre à jour WIN_TAG, WIN_ZIP et WIN_SHA256 (fichier checksums.sha256 de la version).

set -euo pipefail
cd "$(dirname "$0")/.."
ROOT="$(pwd)"

FFMPEG_VERSION="8.1"
# Build Mac : version + options. Changer cette valeur fait recompiler le FFmpeg Mac déjà présent.
# VideoToolbox (décodage ProRes matériel d'Apple) : framework système, compatible LGPL.
MAC_BUILD="${FFMPEG_VERSION} videotoolbox"
WIN_TAG="autobuild-2026-11-30-12-45"
WIN_ZIP="ffmpeg-n8.1.3-1018-g945159fc5b-win64-lgpl-8.1.zip"
WIN_SHA256="a38f0e8a61686838186ac51e7b81afe3e23a5950b5e9346b38114689da8e02bc"
WIN_URL="https://github.com/BtbN/FFmpeg-Builds/releases/download/${WIN_TAG}/${WIN_ZIP}"

sha256() { shasum -a 256 "$1" 2>/dev/null | cut -d' ' -f1 || sha256sum "$1" | cut -d' ' -f1; }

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
  if [[ -x vendor/ffmpeg/mac/ffmpeg && -x vendor/ffmpeg/mac/ffprobe && -f vendor/ffmpeg/mac/LICENSE.txt \
        && "$(cat vendor/ffmpeg/mac/VERSION 2>/dev/null)" == "$MAC_BUILD" && "${FORCE:-0}" != "1" ]]; then
    echo "macOS FFmpeg ${FFMPEG_VERSION} already present."
  else
    command -v clang >/dev/null || { echo "Xcode command line tools missing: xcode-select --install"; exit 1; }
    TARBALL="vendor/ffmpeg-${FFMPEG_VERSION}.tar.xz"
    if [[ ! -f "$TARBALL" ]]; then
      echo "Downloading FFmpeg ${FFMPEG_VERSION} source..."
      # Sous un nom provisoire : un téléchargement interrompu ne laisse pas un fichier tronqué
      # qui bloquerait tous les builds suivants.
      curl -fL --progress-bar -o "$TARBALL.part" "https://ffmpeg.org/releases/ffmpeg-${FFMPEG_VERSION}.tar.xz"
      tar tf "$TARBALL.part" >/dev/null || { rm -f "$TARBALL.part"; echo "FFmpeg source download is damaged, run the build again."; exit 1; }
      mv "$TARBALL.part" "$TARBALL"
      echo "FFmpeg source SHA-256: $(sha256 "$TARBALL")"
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
          --disable-gpl --disable-nonfree --disable-autodetect --enable-zlib --enable-videotoolbox \
          --enable-static --disable-shared --disable-doc --disable-ffplay --disable-network \
          --disable-debug ${EXTRA[@]+"${EXTRA[@]}"} >/dev/null \
        && make -j"$(sysctl -n hw.ncpu)" ffmpeg ffprobe >/dev/null )
    done
    for B in ffmpeg ffprobe; do
      lipo -create -output "vendor/ffmpeg/mac/$B" "$WORK/src-arm64/$B" "$WORK/src-x86_64/$B"
      chmod +x "vendor/ffmpeg/mac/$B"
    done
    cp "$WORK/src-arm64/COPYING.LGPLv2.1" vendor/ffmpeg/mac/LICENSE.txt
    echo "$MAC_BUILD" > vendor/ffmpeg/mac/VERSION
    echo "macOS FFmpeg ready: $(vendor/ffmpeg/mac/ffmpeg -version | head -1)"
  fi
fi

# ---------- Windows ----------
if [[ $WANT_WIN != 1 ]]; then
  :
elif [[ -f vendor/ffmpeg/win/ffmpeg.exe && -f vendor/ffmpeg/win/ffprobe.exe && -f vendor/ffmpeg/win/LICENSE.txt \
        && "$(cat vendor/ffmpeg/win/VERSION 2>/dev/null)" == "$WIN_ZIP" && "${FORCE:-0}" != "1" ]]; then
  echo "Windows FFmpeg already present (${WIN_ZIP})."
else
  echo "Downloading ${WIN_ZIP}..."
  curl -fL --progress-bar -o "$WORK/win.zip" "$WIN_URL"
  GOT="$(sha256 "$WORK/win.zip")"
  if [[ "$GOT" != "$WIN_SHA256" ]]; then
    echo "Windows FFmpeg refused: SHA-256 is $GOT, expected $WIN_SHA256."
    exit 1
  fi
  unzip -q "$WORK/win.zip" -d "$WORK/win"
  D="$(find "$WORK/win" -maxdepth 1 -mindepth 1 -type d | head -1)"
  # La licence part avec les exécutables : sans elle, pas de build.
  [[ -f "$D/LICENSE.txt" ]] || { echo "Windows FFmpeg refused: no LICENSE.txt in the archive."; exit 1; }
  cp "$D/bin/ffmpeg.exe" "$D/bin/ffprobe.exe" "$D/LICENSE.txt" vendor/ffmpeg/win/
  echo "$WIN_ZIP" > vendor/ffmpeg/win/VERSION
  echo "Windows FFmpeg ready (SHA-256 verified)."
fi
