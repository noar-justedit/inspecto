# Changelog

## 0.4.1 (2026-12-02)

Fixed
- "Picture measurements could not run" on every file on Mac and Windows: the measurements used an FFmpeg filter (cropdetect) that is missing from the LGPL FFmpeg shipped with inspecto. Legal range, saturation, RGB gamut, log look, black and white, repeated lines, interlace, black borders, letterbox and the active picture height of the delivery spec were not checked. The non-black area is now measured with LGPL filters only, with the same result.

Changed
- Timeline: one line per audio channel (A1 L, A1 R, A2...), channels of the same track grouped together. An issue found on one channel (clipping, DC offset, silence...) is drawn on that channel's line; an issue about the whole track spans all its lines. The JSON report gives the channel of each issue (`channel`).

Build
- Windows build from the Mac: the installer's integrity is checked right after it is made (the same check Windows runs when it opens the installer); a damaged installer is deleted and the build fails.

## 0.4.0 (2026-12-02)

New
- **True peak** check: inter-sample peaks located on the timeline (4x oversampling, ITU-R BS.1770), -2 dBTP by default.
- **Loudness standards**: France PAD (CST-RT-040), EBU R128 and R128 s1, UK DPP, ATSC A/85, OP-59, ARIB TR-B32, GY/T 282, Netflix / Disney+ / HBO, Amazon Prime Video, Spotify, YouTube, TIDAL, Apple, Amazon Music, Deezer, AES Streaming, Sony ASWG. A standard fills the target, the tolerance, the short-term and LRA limits and the true peak limit. Standards measured on dialogue are marked indicative.
- **Delivery specification** check: container, resolution, exact frame rate, scan, codec, bit depth, chroma, colour, range, bitrate, audio tracks, channels, codec, sample rate and bit depth, start timecode, duration, active picture height, programme starting on a round hour. Saved with the profile, imported and exported as JSON.
- **Presets** zone at the bottom of the Checks column: Load, Save, Reset, Import, Export (JSON files). Replaces the own profiles shown next to Rushes and Master.
- **PAD France (CST-RT-040)** preset to import (`presets/PAD_France_CST-RT-040.json`): Master checks, CST loudness (short and long form chosen from the duration) and true peak, RGB gamut 5-246, delivery spec of the PAD file.
- **Letterbox size changes** check (experimental).
- Separate mono tracks next to each other (1-2, 3-4...) are measured together as a stereo programme for loudness, true peak and phase.
- Identical issues close to each other are grouped into one, with every occurrence kept on the timeline.
- Timeline zoom with the same buttons and shortcuts as the viewer; Cmd + wheel zooms what is under the pointer.
- Cmd + / Cmd - / Cmd 0 zoom the viewer or the timeline (the whole interface no longer scales).
- Meters: click to switch between sample peak and true peak.
- Interface in English by default; French in Settings (gear button, top right).
- A group switch is on as soon as one of its checks is on (no more half-way position).
- Tighter issue list.
- Command line: `--preset`, `--standard`, `--spec`, `--list-standards`; unknown options are refused; exit code 3 for a wrong usage.

Fixed
- MXF, MKV, TS, MTS and AVI files were not analysed (FFmpeg refused an option that only exists for MOV/MP4).
- A pass that failed was taken for a clean result. It is now an error in the report: "... could not run". A file without picture or without sound says so.
- Command line: a relative path silently skipped the picture measurements.
- A truncated file whose picture has no size blocked the whole batch.
- HTML report: a timecode tag containing HTML was not escaped. CSV: formulas are neutralised, every text column is quoted when needed.
- Field order: `tb` / `bt` tags were misread. Gamut: false errors on RGB sources. 16-bit RGB sources: wrong scale. Rotated video: wrong geometry.
- TS / MTS: bitrate computed from the first packet; huge timestamps no longer stop the program.
- Phase check at 44.1 kHz; duplicate check on files of unknown length; false "truncated" error on trimmed MP4 files.
- Stop also stops the bitrate, comparison, loudness and phase passes.
- File list: the Remove and Reveal buttons did not answer; an analysed file can be removed.
- Player: reverse playback memory, picture frozen when the sound ends before the picture or the output is unplugged, loop on a very short range, leaked processes when the audio output cannot open.
- An issue ignored while a batch runs stays ignored; a second report in the same folder no longer overwrites the first; shortcuts no longer act behind an open window.
- Windows: opening the report from a folder named like `R&D`.
- Update check: HTTPS only, size limit, link limited to the inspecto repository.

Build
- Windows FFmpeg pinned to a dated build and verified by its SHA-256; the FFmpeg licence is required in the installer and the app.
- Mac: the app then the DMG are notarised and stapled, Apple's log is shown on a refusal, Gatekeeper check at the end; a DMG that is not notarised is named `NOT_NOTARISED`.

## 0.3.1 (2026-12-01)

- Report: choose the formats with switches (HTML, PDF, CSV, JSON). New PDF report (A4, with thumbnails).
- The profile (Rushes, Master, your profiles) is chosen right above the Analyze button.
- Footer: version on the left, (i) button on the right (about inspecto).
- Issue level "CHECK" renamed "WARNING" (the file verdict stays OK / CHECK / PROBLEM).
- Windows: no more console windows flashing during the analysis.
- Fix: the timeline panel shrank by itself after being enlarged.
- Command line: `--format html,json,csv,pdf`.
- Update notice at launch when a newer version is on GitHub (Download / Cancel).

## 0.3.0 (2026-12-01)

- Detection settings for each check: sensitivity Low / Normal / High, or exact values. Your own profiles next to Rushes and Master ("Save as profile…").
- Checks are turned on and off with switches; one switch per group (File, Motion, Picture, Audio).
- Issues are numbered and carry an icon of their type. Filters by type, with a menu per type.
- Ignore an issue (false positive): out of the verdict, listed as ignored in the report, remembered when the file is analysed again.
- Viewer: J K L (forward and reverse, ×1 to ×8), IN, OUT and loop, zoom (Cmd or Ctrl + wheel, wheel click to pan, buttons), one meter per audio track.
- Centre view: file name, large timecode and frame number above the picture; selected issue and full media information below.
- Analysis can be paused and stopped.
- New app icon; app name in white.
- macOS: delivered as a DMG installer (app, Applications shortcut and command line tool).
- Windows: delivered as an installer for the current user (Start menu shortcut, uninstaller).
- Build scripts prepare FFmpeg themselves the first time.
- Command line: `--set <setting>=<value>` and `--list-settings`.

## 0.2.0 (2026-12-01)

- Viewer: playback with sound, frame by frame at full resolution when paused.
- Timeline: picture track and one waveform per audio track, issues at their timecode; click an issue or the timeline to move the playhead; zoom.
- Shortcuts: Space, ← →, ↑ ↓ (previous / next issue), M (mute).
- Every check shows a short description on hover.
- Reveal button for each file of the list (Finder / Explorer).
- Resizable columns; column widths and window size are kept between launches.
- App icon and app name in the house style.
- Fix: report thumbnails could show the frame before the event.

## 0.1.0 (2026-11-30)

First version.

- Automatic QC by exception for camera files, proxies and delivery masters.
- Two ready-made profiles, Rushes and Master; every check can be ticked or unticked.
- File: decoding errors and truncated files, bitrate per second, I/P/B frame types, timecode consistency, duplicate files.
- Motion: repeated frames, freezes, cadence and retimes, isolated black / white / foreign frames, very short shots, dropped frames at regular intervals (experimental), interlacing and field order.
- Picture: crushed blacks and clipped whites, broadcast legal range, over-saturation, RGB gamut (EBU R103), black and white sections, log look, black borders / letterbox / rotation, repeated lines, loss of focus (experimental), upscaled picture (experimental).
- Audio: peaks, clipping, DC offset, silence and muted tracks, dropouts, stereo phase, loudness EBU R128, test tone.
- Comparison with a source file (PSNR, SSIM).
- Report in HTML (with thumbnails), CSV and JSON. Command line tool.
- Interface in English and French.
