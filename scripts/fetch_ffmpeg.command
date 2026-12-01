#!/bin/bash
# Prépare ou met à jour FFmpeg pour les deux plateformes (Mac et Windows) en une fois.
# Les scripts de build le font déjà d'eux-mêmes quand FFmpeg manque : ce script sert surtout
# à forcer une mise à jour (FORCE=1) après un changement de version dans fetch_ffmpeg.sh.
set -euo pipefail
cd "$(dirname "$0")"
finish() { echo; read -r -p "Press Enter to close." _ || true; }
trap finish EXIT
./fetch_ffmpeg.sh mac win
echo "Done: $(cd .. && pwd)/vendor/ffmpeg"
