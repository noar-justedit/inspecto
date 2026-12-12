# Third-party notices

## FFmpeg

inspecto ships `ffmpeg` and `ffprobe` as separate executables, under the GNU Lesser General
Public License (no GPL or non-free component). The licence text is installed with them
(`FFMPEG_LICENSE.txt`).

- macOS: built from the official FFmpeg source by `scripts/fetch_ffmpeg.sh` (version and
  configure options are in that script). Licence: LGPL v2.1 or later,
  https://www.gnu.org/licenses/old-licenses/lgpl-2.1.html
- Windows: LGPL build from https://github.com/BtbN/FFmpeg-Builds. The exact build (dated tag,
  file name, SHA-256) is fixed in `scripts/fetch_ffmpeg.sh`. This build enables FFmpeg's
  "version 3" option: its licence is LGPL v3, https://www.gnu.org/licenses/lgpl-3.0.html
  The build scripts and the list of libraries it contains are in the BtbN repository, at the
  dated tag.
- Source code: https://ffmpeg.org/download.html and https://github.com/FFmpeg/FFmpeg

You may replace the bundled executables with your own build: inspecto looks for them in the
`INSPECTO_FFMPEG_DIR` folder, then next to the inspecto executable, then in the PATH.

## Rust crates

inspecto is built with eframe / egui (MIT or Apache-2.0), cpal (Apache-2.0), rfd (MIT),
serde, serde_json and anyhow (MIT or Apache-2.0), genpdf, printpdf and image (MIT or Apache-2.0,
PDF report), rustface (BSD-2-Clause, face detection), rayon (MIT or Apache-2.0, parallel computing), and winresource (MIT, Windows build only). The full dependency tree (about 190 crates per platform, listed in
`Cargo.lock`) uses permissive licences only: MIT, Apache-2.0, Zlib, BSD-2/3-Clause, ISC, 0BSD,
Unlicense, Unicode-3.0, CC0-1.0, BSL-1.0. Dual-licensed crates are used under their permissive option.

egui's default fonts (crate `epaint_default_fonts`) are distributed under the SIL Open Font
Licence 1.1 (Hack, Noto Emoji, emoji-icon-font) and the Ubuntu Font Licence 1.0 (Ubuntu-Light).

## Face detection model

The soft-face check uses the SeetaFace frontal face detection model
(`assets/models/seeta_fd_frontal_v1.0.bin`, embedded in the app) through the Rust port rustface
(https://github.com/atomashpolskiy/rustface). Copyright (c) 2016, Visual Information Processing
and Learning (VIPL) group, Institute of Computing Technology, Chinese Academy of Sciences, BSD
2-Clause licence (`assets/models/SEETAFACE_LICENSE.txt`). Detection runs locally; no picture
leaves the computer.

## NSIS

The Windows installer is built with NSIS (zlib/libpng licence, https://nsis.sourceforge.io).

## Inter font

The PDF report uses Inter Regular and Bold (`assets/fonts/Inter-*.ttf`, Latin subset from
Fontsource), by The Inter Project Authors, under the SIL Open Font Licence 1.1
(`assets/fonts/OFL-Inter.txt`).

## Poppins font

The app name is drawn with Poppins SemiBold (`assets/fonts/Poppins-SemiBold.ttf`), by the Indian
Type Foundry and Jonny Pinhorn, under the SIL Open Font Licence 1.1 (`assets/fonts/OFL.txt`).

## Icon

The app icon uses the "search-check" icon from Lucide (https://lucide.dev), ISC licence:
Copyright (c) for portions of Lucide are held by Cole Bemis 2013-2022 as part of Feather (MIT).
All other copyright (c) for Lucide are held by Lucide Contributors 2022.

## Detection methods

The temporal detector and the black border detector are ports of QC scripts written by
Manuel López (DigitalFrozen). The focus checks (sharpest area of a grid, soft face, duration
before an alert) follow his suggestions.
