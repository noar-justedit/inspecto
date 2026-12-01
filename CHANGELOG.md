# Changelog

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
