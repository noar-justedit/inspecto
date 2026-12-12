# inspecto

Automatic picture and audio QC, by exception. inspecto analyses camera files, proxies or
delivery masters without supervision and only reports the sections that need a human look,
with timecode and a thumbnail. It does not replace your eyes: it tells you where to look.

![inspecto: files, checks, viewer with crushed blacks highlighted, issues, timeline](docs/screenshots/main.png)

Two ready-made profiles:

- **Rushes**: proxies and camera files on set. *Should this shot be reshot?*
- **Master**: delivery files. *Is this file deliverable?*

Every check can be turned on or off, and tuned, before the analysis.

<img src="docs/screenshots/checks.png" alt="Checks panel: checks grouped by File, Motion, Picture, Audio and Reference" width="320">

## Checks

| Group | Checks |
|---|---|
| File | decoding errors and truncated files, bitrate per second, I/P/B frame types, timecode consistency, duplicate files, delivery specification |
| Motion | repeated frames, freezes, frame rate conversions (e.g. 23.976 -> 25), retimes, cadences, posterization, inserted black, white or uniform frames, dropped frames at regular intervals*, interlacing and field order (only for files not flagged as progressive) |
| Picture | crushed blacks and clipped whites, broadcast legal range (16-235), over-saturation, RGB gamut over / under (EBU R103), black and white sections, log look (missing LUT?), black borders, letterbox, rotation, letterbox size changes*, repeated lines (tape transfers), loss of focus*, soft face*, upscaled picture*, editing software warnings left in the export* (Premiere Pro Warp Stabilizer / Morph Cut banner, red Media Offline screen; on by default for masters) |
| Audio | peaks, clipping, DC offset, silence and muted tracks, dropouts, stereo phase, true peak, loudness against a standard (integrated, short-term, LRA), test tone |
| Reference | PSNR and SSIM against a source file |

\* Experimental: indicative only, confirm by eye.

Supported files: everything FFmpeg can decode (ProRes, ProRes RAW, DNxHD/HR, XAVC, H.264,
H.265, MXF, MOV, MP4…). Formats that need a manufacturer SDK (Blackmagic RAW, ARRIRAW, R3D,
X-OCN, Cinema RAW Light) are not supported yet.

## Viewer and timeline

Add clips with Browse (or Add folder, or drag and drop), then Analyze. Select a file after the analysis:

- above the picture: file name, timecode and frame number; on the right, one meter per audio track;
- above the picture, on the right: one meter per audio track; click the meters to switch between sample peak and true peak;
- zoom: Cmd + wheel (Ctrl + wheel on Windows), Cmd + / Cmd − / Cmd 0, or the − + FIT 1:1 buttons; drag the zoomed picture to pan;
- transport: IN, previous issue, previous frame, play, next frame, next issue, OUT, loop between IN and OUT;
- below: the selected issue with its detail, and the full media information;
- black borders: when a border issue is selected, the border area blinks in red on the picture;
- crushed blacks and clipped highlights: when one of these issues is selected, the pixels at black or at peak white blink with red stripes (zebra);
- the timeline shows the picture issues, the shots found by the analysis (one block per shot,
  in alternating greys like an editing timeline, with its thumbnail, number and length; the
  Picture line is shaded the same way; click a shot to go to its first frame) and one line per audio channel (A1 L, A1 R, A2…),
  with every issue at its timecode; click an issue, or anywhere inside its duration, to select
  it. The same zoom shortcuts and buttons work on the timeline when the pointer is over it;
- **analysis range**: Range in and Range out (timeline, top right) set the part of the file that
  counts, at the playhead, to leave out opening titles or end credits, or to check one passage.
  A file can be played and given a range before its first analysis: select it in the list. The
  next analysis reads only that part (much faster on a long master); issues outside are left
  out of the list, the verdict and the report. Full file brings them back, and the next
  analysis reads the whole file again. After a partial analysis, "Part analysed" above the issues
  reminds that nothing was checked outside. The range is kept for each file. It is separate
  from IN and OUT, which only drive playback.

Shortcuts: `Space` play / pause, `J` `K` `L` (reverse, pause, forward; press J or L again for
×2, ×4, ×8), `←` `→` frame by frame, `↑` `↓` previous / next issue, `I` `O` IN and OUT, `M` mute.
Sound plays at normal speed only.

## Issues

Choose the base profile (Rushes or Master) right above the Analyze button, or load a preset (below). During the
analysis, Pause / Resume and Stop replace it.

Every issue has a number and a type icon (file, motion, picture, audio). The type buttons above
the list show or hide a type; their arrow chooses the checks shown. Right-click an issue, or use
the button under the picture, to **ignore** it (false positive): it no longer counts in the
verdict, appears as ignored in the report, and is remembered when the file is analysed again.

## Checks and settings

Each check has a switch; each group has one too. The arrow of a check opens its settings: a
sensitivity (Low, Normal, High) or exact values. The repeated-frame checks have no settings:
their thresholds are fixed (see Credits). A group switch is on as soon as one of its
checks is on (the counter says how many); click it to turn the whole group off, or on.

**Presets.** At the bottom of the Checks column: **Load** a saved preset (the cross deletes it),
**Save** the current checks and settings as a preset, **Reset** to the loaded preset, **Import** a
preset file, **Export** the current checks and settings to a file (JSON) for another computer.
Column widths, window size, your profiles and ignored issues are kept between launches.

**Loudness standards.** In the Loudness settings, pick a standard (France PAD CST-RT-040, EBU R128,
ATSC A/85, UK DPP, Netflix, Spotify…): it fills the target, the tolerance, the short-term and LRA
limits, and the limit of the True peak check. Each standard shows its source document. Standards
measured on dialogue (Netflix, Disney+, HBO, Amazon Prime Video) are indicative: inspecto measures
the whole programme. Mono tracks next to each other are measured as stereo pairs.

**Delivery specification.** The arrow of the "Delivery specification" check opens the spec of the
profile: container, resolution, frame rate (exact: 29.97 means 30000/1001), scan, codec, audio
layout, start timecode… A field left on "Any" is not checked. Every difference is an error, and
the report says COMPLIANT or NOT COMPLIANT. Save the profile to keep the spec; Import / Export
exchange it as a JSON file. inspecto compares what the file declares, not the full MXF structure.

**PAD France.** The PAD France preset comes with inspecto: choose it in Presets > Load. It follows the
CST-RT-040-TV recommendation (v1.2, 2016): Master
checks (editing software warnings included), loudness -23 LUFS (±1 LU above two minutes; maximum with short-term ≤ -20 LUFS up to two
minutes), true peak -3 dBTP, RGB gamut 5-246, and the PAD file spec (MXF, 1920×1080, 25i, MPEG-2
4:2:2 50 Mb/s, 8 mono PCM 24-bit 48 kHz tracks). The codec is our reading of the AS-10 shim named
by the document: check it against your broadcaster's own sheet.

The interface is in English; French is in Settings (gear button, top right).

## Report

"Save report" asks which formats to write (switches): HTML (readable, with thumbnails), PDF
(A4, to print or send), CSV (spreadsheet), JSON (all data). The choice is kept.

![PDF report](docs/screenshots/report_pdf.png)

The files are named after the analysed file and the date and time of the save (UTC), for
example `inspecto_TheHive_20261208-1430.*` (`+3` after the name for a batch of four files); if
the folder already holds a report with that name, the new one is named `… 2`, and so on. The HTML report contains images of your media.

During the analysis, the row of the file being analysed fills up with its progress, and the
status line gives the time left for this file and for the whole batch.

<img src="docs/screenshots/progress.png" alt="File list during the analysis: the row fills up, with the percentage and the time left" width="400">

The HTML and JSON reports, and the command line, give the time of each step of the analysis
(decoding, measurements, audio, faces, classification), with the share of inspecto's own work
and of the wait for FFmpeg. The reading passes run in parallel: the longest one sets the total.

## Command line

```
inspecto [--profile rushes|master | --preset preset.json] [--enable check] [--disable check]
         [--standard id] [--spec spec.json] [--set setting=value]
         [--format html,json,csv,pdf] [--reference source.mov] [--out folder]
         [--range in-out] [--no-thumbnails] [--dump-sharpness] <files or folders>
inspecto --list-checks
inspecto --list-settings
inspecto --list-standards
```

`--range` analyses only part of each file: source timecodes (`01:00:10:00-01:02:00:00`) or
frame numbers from the first frame (`250-3000`), both included.

`--dump-sharpness` also writes, for each file, the sharpness of every measured frame, area by
area (CSV, numbers only, no picture): it helps tuning the focus checks on your own footage.

**Focus.** The picture is cut into a grid of 8 × 6 areas; a frame is as sharp as its sharpest
area, so an intentionally soft background does not count. inspecto reports a shot with no sharp
area for at least 3 s (a focus pull is shorter), a shot soft from start to end, a take softer than
the other takes of the same shot, and a face (frontal, judged once per second) clearly softer than
another area of the picture for at least 3 s. These checks are experimental and tuned to report
few, obvious cases.

The exit code is 0 when every file is OK, 1 when something needs checking, 2 on a problem or an
unreadable file, 3 on a wrong usage or when FFmpeg is not found.

## Updates

At launch, inspecto reads `version.json` on GitHub. When a newer version is published, it offers
to download it (Download / Cancel); a version you cancel is not offered again. Only a link to the
inspecto repository is ever opened. The file is read
with the system's `curl` (macOS, Windows 10 and later); offline, nothing happens.

## Build

Requirements on the Mac: [Rust](https://rustup.rs) and the Xcode command line tools.

1. `build_mac.command`: DMG installer `dist/mac/inspecto_vX.Y.Z_mac.dmg` with the universal
   app (Apple Silicon + Intel), an Applications shortcut and the command line tool. Signed with
   your Developer ID when one is installed, notarised with the keychain profile
   `inspecto-notarization` (or the one given in `NOTARY_PROFILE`). The build ends with
   `NOTARISED. Ready to publish`; otherwise the DMG is named `..._NOT_NOTARISED.dmg` and the
   reason is printed.
2. `build_windows.command`: Windows installer `dist/windows/inspecto_vX.Y.Z_windows_setup.exe`,
   built from the Mac (needs `brew install mingw-w64 makensis`). It installs inspecto for the
   current user, without administrator rights, with a Start menu shortcut and an uninstaller.
   On a Windows PC, `build_windows.bat` builds the same installer with the MSVC toolchain and
   NSIS. The installer is not signed: Windows SmartScreen warns at the first launch.
   The Mac build checks the installer right after making it (`scripts/check_nsis.py`, same
   integrity check as Windows runs at launch) and deletes it if it is damaged. To check a copy
   on another machine: `python3 scripts/check_nsis.py inspecto_vX.Y.Z_windows_setup.exe`.

On Mac, ProRes 4:2:2 is decoded by the Mac's hardware decoder (VideoToolbox), with FFmpeg's
software decoder as fallback; `INSPECTO_NO_HWACCEL=1` turns it off (start the app from the Terminal with `INSPECTO_NO_HWACCEL=1 /Applications/inspecto.app/Contents/MacOS/inspecto`). Apple's decoder and FFmpeg's do not give bit-identical pictures: measurements of a ProRes file can differ very slightly between Mac and Windows.

FFmpeg (LGPL) is prepared by the build scripts the first time and kept in `vendor/ffmpeg/`:
built from source for macOS (about 15 min, once), downloaded from BtbN for Windows (one dated
build, verified by its SHA-256). `scripts/fetch_ffmpeg.command` prepares both at once. To change
FFmpeg, edit the values at the top of `scripts/fetch_ffmpeg.sh`: the next build fetches it again.

Tests: `cargo test` (the end-to-end tests need `ffmpeg` and `ffprobe` in the PATH, or in
`INSPECTO_FFMPEG_DIR`; without them they are skipped). Run them with an LGPL FFmpeg like the one
inspecto ships: `INSPECTO_FFMPEG_DIR` points to it, and `INSPECTO_TEST_MAKER` to a full FFmpeg
(with libx264) that makes the test files.

## Credits

The temporal detector (repeated frames, freezes, cadence, posterization, dropped frames) and the
black border detector are ports of QC scripts written by Manuel López (DigitalFrozen), who also
suggested the project. Since 0.6.0 the temporal detector follows his method v11.4: a nearly
identical pair of frames only counts as a repeat when it stands out clearly from the
neighbouring frames of the same shot, or when a regular pattern confirms it, so that slow
natural motion is not reported. He validated it on a finished feature film and on a master with
known defects. Since 0.6.1 inserted uniform frames follow his method v11.6: what counts is an
abrupt interruption of the picture by one or a few uniform frames (render error, gap in the
edit), not the black itself, so titles, credits and dark scenes are not reported. Since 0.8.0
the temporal detector follows his method v11.11: posterization is confirmed on the same
measurements as every other repeat, repeat patterns are classified (frame rate conversion,
retime, posterization, cadence, hold) and repeats inside intentional black are left out.

## Licence

MIT. FFmpeg is bundled as separate LGPL executables: see `THIRD_PARTY_NOTICES.md`.
