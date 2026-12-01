# Third-party notices

## FFmpeg

inspecto ships `ffmpeg` and `ffprobe` as separate executables, built under the GNU Lesser
General Public License v2.1 or later (no GPL or non-free component).

- macOS: built from the official FFmpeg source by `scripts/fetch_ffmpeg.sh`
  (version and configure options are in that script).
- Windows: LGPL build from https://github.com/BtbN/FFmpeg-Builds (version pinned in the same script).
- Source code: https://ffmpeg.org/download.html and https://github.com/FFmpeg/FFmpeg
- Licence: https://www.gnu.org/licenses/old-licenses/lgpl-2.1.html

You may replace the bundled executables with your own build: inspecto looks for them in the
`INSPECTO_FFMPEG_DIR` folder, then next to the inspecto executable, then in the PATH.

## Rust crates

inspecto is built with eframe / egui (MIT or Apache-2.0), cpal (Apache-2.0), rfd (MIT), sys-locale,
serde, serde_json and anyhow (MIT or Apache-2.0), genpdf, printpdf and image (MIT or Apache-2.0,
PDF report), and winresource (MIT, Windows build only). The full dependency tree (about 160 crates, listed in
`Cargo.lock`) uses permissive licences only: MIT, Apache-2.0, Zlib, BSD-2/3-Clause, ISC, 0BSD,
Unlicense, Unicode-3.0. Dual-licensed crates are used under their permissive option.

egui's default fonts (crate `epaint_default_fonts`) are distributed under the SIL Open Font
Licence 1.1 (Hack, Noto Emoji, emoji-icon-font) and the Ubuntu Font Licence 1.0 (Ubuntu-Light).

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
Manuel López (DigitalFrozen).
