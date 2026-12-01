# inspecto

Automatic picture and audio QC, by exception. inspecto analyses camera files, proxies or
delivery masters without supervision and only reports the sections that need a human look,
with timecode and a thumbnail. It does not replace your eyes: it tells you where to look.

![inspecto: files, checks, viewer with the selected issue, timeline](docs/screenshots/main.png)

Two ready-made profiles:

- **Rushes**: proxies and camera files on set. *Should this shot be reshot?*
- **Master**: delivery files. *Is this file deliverable?*

Every check can be turned on or off, and tuned, before the analysis.

## Checks

| Group | Checks |
|---|---|
| File | decoding errors and truncated files, bitrate per second, I/P/B frame types, timecode consistency, duplicate files |
| Motion | repeated frames, freezes, cadence (24 in 25, retimes), isolated black / white / foreign frames, very short shots, dropped frames at regular intervals*, interlacing and field order |
| Picture | crushed blacks and clipped whites, broadcast legal range (16-235), over-saturation, RGB gamut over / under (EBU R103), black and white sections, log look (missing LUT?), black borders, letterbox, rotation, repeated lines (tape transfers), loss of focus*, upscaled picture* |
| Audio | peaks, clipping, DC offset, silence and muted tracks, dropouts, stereo phase, loudness EBU R128 (integrated, LRA, true peak), test tone |
| Reference | PSNR and SSIM against a source file |

\* Experimental: indicative only, confirm by eye.

Supported files: everything FFmpeg can decode (ProRes, ProRes RAW, DNxHD/HR, XAVC, H.264,
H.265, MXF, MOV, MP4…). Formats that need a manufacturer SDK (Blackmagic RAW, ARRIRAW, R3D,
X-OCN, Cinema RAW Light) are not supported yet.

## Viewer and timeline

Select a file after the analysis:

- above the picture: file name, timecode and frame number; on the right, one meter per audio track;
- zoom: Cmd + wheel (Ctrl + wheel on Windows) or the − + FIT 1:1 buttons; wheel click and drag to pan;
- transport: IN, previous issue, previous frame, play, next frame, next issue, OUT, loop between IN and OUT;
- below: the selected issue with its detail, and the full media information;
- the timeline shows the picture track and one track per audio stream, with every issue at its
  timecode; click an issue, or anywhere inside its duration, to select it.

Shortcuts: `Space` play / pause, `J` `K` `L` (reverse, pause, forward; press J or L again for
×2, ×4, ×8), `←` `→` frame by frame, `↑` `↓` previous / next issue, `I` `O` IN and OUT, `M` mute.
Sound plays at normal speed only.

## Issues

Choose the profile (Rushes, Master or one of yours) right above the Analyze button. During the
analysis, Pause / Resume and Stop replace it.

Every issue has a number and a type icon (file, motion, picture, audio). The type buttons above
the list show or hide a type; their arrow chooses the checks shown. Right-click an issue, or use
the button under the picture, to **ignore** it (false positive): it no longer counts in the
verdict, appears as ignored in the report, and is remembered when the file is analysed again.

## Checks and settings

Each check has a switch; each group has one too. The arrow of a check opens its settings: a
sensitivity (Low, Normal, High) or exact values. "Save as profile…" keeps the current checks and
settings as your own profile, shown next to Rushes and Master (right-click it to delete it).
Column widths, window size, your profiles and ignored issues are kept between launches.

## Report

"Save report" asks which formats to write (switches): HTML (readable, with thumbnails), PDF
(A4, to print or send), CSV (spreadsheet), JSON (all data). The choice is kept.

![PDF report](docs/screenshots/report_pdf.png)

`Save report` writes three files in the chosen folder:

- `inspecto_report.html`: self-contained page with thumbnails (it contains images of your media);
- `inspecto_report.csv`: one line per event;
- `inspecto_report.json`: everything, for other tools.

## Command line

```
inspecto [--profile rushes|master] [--enable check] [--disable check]
         [--set setting=value] [--format html,json,csv,pdf] [--reference source.mov]
         [--out folder] <files or folders>
inspecto --list-checks
inspecto --list-settings
```

The exit code is 0 when every file is OK, 1 when something needs checking, 2 on a problem.

## Updates

At launch, inspecto reads `version.json` on GitHub. When a newer version is published, it offers
to download it (Download / Cancel); a version you cancel is not offered again. The file is read
with the system's `curl` (macOS, Windows 10 and later); offline, nothing happens.

## Build

Requirements on the Mac: [Rust](https://rustup.rs) and the Xcode command line tools.

1. `build_mac.command`: DMG installer `dist/mac/inspecto_vX.Y.Z_mac.dmg` with the universal
   app (Apple Silicon + Intel), an Applications shortcut and the command line tool. Signed with
   your Developer ID when one is installed, notarised with the keychain profile
   `inspecto-notarization` (or the one given in `NOTARY_PROFILE`).
2. `build_windows.command`: Windows installer `dist/windows/inspecto_vX.Y.Z_windows_setup.exe`,
   built from the Mac (needs `brew install mingw-w64 makensis`). It installs inspecto for the
   current user, without administrator rights, with a Start menu shortcut and an uninstaller.
   On a Windows PC, `build_windows.bat` does the same with the MSVC toolchain and NSIS.

FFmpeg (LGPL) is prepared by the build scripts the first time and kept in `vendor/ffmpeg/`:
built from source for macOS (about 15 min, once), downloaded from BtbN for Windows.
`scripts/fetch_ffmpeg.command` prepares both at once; run it with `FORCE=1` to update FFmpeg
after changing `FFMPEG_VERSION` in `scripts/fetch_ffmpeg.sh`.

## Credits

The temporal detector (repeated frames, freezes, cadence) and the black border detector are
ports of QC scripts written by Manuel López (DigitalFrozen), who also suggested the project.

## Licence

MIT. FFmpeg is bundled as separate LGPL executables: see `THIRD_PARTY_NOTICES.md`.
