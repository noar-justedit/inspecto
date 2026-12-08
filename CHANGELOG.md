# Changelog

## 0.7.0 (2026-12-08)

Editing software warnings left in the export, and inserted frames no longer experimental.

Changed
- White and uniform-tone frame insertions are no longer marked experimental (Manuel López: thresholds kept as they are, to refine later if needed; the warnings are meant for manual review anyway).

Added
- "Editing software warnings" (experimental, off by default, Picture group): the Premiere Pro Warp Stabilizer or Morph Cut analysis banner left in the export (a saturated band of one colour across the whole width, in the middle of the picture) and the red Media Offline screen of Premiere Pro or Resolve (a still picture almost entirely in one red hue), reported as errors. A banner must cover a whole shot, from its first to its last frame, and sit between 40 and 60 % of the height: a caption or title band that comes in and goes out within the shot is not reported. Measured on the quarter-size colour copy already made by the measurement pass: no extra decoding. Tuned on two real Premiere Pro exports (UHD, "Click Analyze to begin." and Media Offline between two shots). The grey Media Composer screen is not covered.


## 0.6.1 (2026-12-08)

Inserted frames (Manuel López's method v11.6) and analysis of part of a file.

Changed
- Inserted uniform frames replace the black checks. One to ten black frames, or one or two near-black, white or uniform frames, that abruptly interrupt the picture on both sides (render error, gap left in the edit or the conform) are reported as warnings: "Black frame insertion", "White frame insertion", "Uniform-tone frame insertion". White and other tones are experimental (thresholds still provisional according to Manuel). Measured on the same 256-pixel grey image, no extra decoding.
- No more "Black / near-black" sections and no more isolated flash alerts: titles and credits over black, fades and dark scenes no longer raise anything. A filmed flash keeps grain and structure, so it is not a uniform frame.
- A repeated frame inside an inserted uniform frame (source frame included) is no longer reported separately.

Added
- Analysis of part of a file: a file can be played before its first analysis, and Range in / Range out set the part to read. The analysis then reads only that part (picture, measurements, audio, bitrate, comparison with the source); issues keep the frame numbers and timecodes of the whole file. "Part analysed" is shown above the issues and in the HTML and JSON reports. Full file goes back to the whole file.
- Command line: `--range <in>-<out>`, as source timecodes or frame numbers.

Note
- A range set in an earlier version now also limits the next analysis to that part.


## 0.6.0 (2026-12-08)

New temporal detector, based on Manuel López's method v11.4, which he validated on a finished feature film and on a master with known defects.

Changed
- Repeated frames and freezes: a nearly identical pair of frames is only reported when it stands out clearly from the neighbouring frames of the same shot (both sides), when a regular pattern of at least 8 cycles confirms it, or when a block of at least 4 pairs stands out from both sides. Slow natural motion is no longer reported as repetition: on The Hive (87 min, ARRI Alexa), 0.5.2 reported 65 repeated frames of which 62 were false.
- Measurements on a 256-pixel-wide grey image (display aspect ratio kept) with the worst 6 × 6 tile, plus the 64 × 36 image for shots and periodic patterns. One decoding, as before.
- Posterization and retimes (one new image every N frames) are recognised and reported as one periodic pattern per shot, with the repeats they explain.
- Frames dropped at regular intervals: motion peaks every 5 frames at 25 fps (30 → 25), every 4 or 24 frames at 24 fps.
- Dense passages of temporal alerts in a shot are grouped as one "Complex temporal pattern" to review.
- Black: runs of black or near-black frames (Info); a short black insert or dark uniform insert between two images, and isolated bright flashes, as warnings.
- Freezes, cadences and posterization are warnings, no longer errors: they can be intentional, the QC operator decides.
- The temporal checks have no settings any more (fixed thresholds of the method). "Very short shot" and "isolated foreign / near-black frame" are removed.
- Shots on the timeline: blocks in alternating greys, with number and length, and the Picture line shaded by shot.
- After the reading passes, the file list shows the current step (faces, classification…) instead of a silent 100 %.
- Report files are named after the analysed file and the date and time (UTC), e.g. `inspecto_TheHive_20261208-1430.html`.
- Interlacing is only measured when the file is not flagged as progressive (the measurement is slow: on a feature film, about 30 min instead of 6). A file flagged as progressive but actually interlaced is no longer reported.

Validation
- Replaying Manuel's measurement files (125,440 pairs of The Hive, 6,465 of QC_TEST_MASTER) through inspecto's decisions gives exactly his decision for every pair, the same periodic sectors, and the same final markers.

## 0.5.3 (2026-12-07)

Fixes from Manuel López's tests on proxies from a current shoot.

Fixed
- Loss of focus within the shot: a long out-of-focus passage was only partly reported, because one slightly sharper frame split it. The measurement is now smoothed over one second, and soft passages less than 2 s apart are reported as one. Default threshold ("Soft below") lowered from 45 % to 25 % of the shot's sharpest frames. On Manuel's proxies, out-of-focus passages of 26 s and 15 s were reported as 7.5 s and 3.6 s; they are now reported in full.
- "Frames dropped at regular intervals" was reported on handheld shots with irregular motion. Most intervals must now be exactly the same, as with a real frame-rate conversion, and overlapping reports are merged.
- HTML report: the sharpness score was shown as 0.
- When FFmpeg can no longer be found (app opened from the disk image and the disk image ejected, app replaced while running), every file failed with "No such file or directory". inspecto now looks for FFmpeg again before each analysis, and the message gives the path that was expected.

## 0.5.2 (2026-12-06)

Code review, fixes only.

Fixed
- Black borders, letterbox and the active picture height of the delivery spec: after a black frame (a black leader, for example), the measurements were read on the wrong frames, which moved letterbox issues and could create false ones. Each measurement is now read on its own frame.
- Black borders and letterbox in HD and UHD: the average brightness of each line was wrong (about half its value from 720 px wide), so dark picture edges counted as black bars. The non-black area now gives the same result as before 0.5.0.
- A black leader, a black slug or any uniform picture held for a while was reported as "Freeze / frame hold" and failed the file. Uniform held frames are no longer a freeze (black is still reported as a dark segment).
- Animation on twos (each image held two frames) was called "Irregular cadence"; it is now "Regular cadence: each image held 2 frames".
- The first or last few frames of a file were reported as "Very short shot" or "inserted flat frames".
- Soft face: a face cut by the edge of the picture was measured on the wrong area.
- Analysis range: the range set while a batch was running was lost at the end of the batch. Setting Range in after the end of the range now moves the end to the end of the file (and the reverse). A range that no longer fits a re-analysed file is dropped.
- Saved reports keep the issue numbers shown in the app, and grouped issues only list their occurrences inside the analysis range.
- Timeline: loudness, true peak and phase of a pair of mono tracks are drawn on both tracks. Files with many audio channels (16-track masters) fit in the panel.
- Shot thumbnails: the extraction stops when another file is selected or a new analysis starts, and an FFmpeg process that does not answer is stopped after 15 s.
- The issue counter and the empty-list message take the analysis range into account.
- Command line: an option without its value is an error instead of being ignored; `--profile` and `--preset` cannot be combined; file names that are not valid UTF-8 are accepted; a sharpness CSV that cannot be written no longer stops the batch.

## 0.5.1 (2026-12-06)

Thanks to Manuel López for testing the Rushes profile on proxies from a current shoot.

Changed
- Focus is judged on the sharpest area of the picture (grid of 8 × 6 areas, each judged only if it has enough texture), not on the whole centre: an intentionally soft background no longer counts. A loss of focus must last at least 3 s (setting) to be reported, so focus pulls and adjustments pass. Takes are compared with the same measure.
- Rushes profile: "Silence and muted tracks" is off by default (a quiet set and unused channels are normal on a shoot). Clipping, DC offset and dropouts stay on.
- Silence: the level under which a track counts as muted can be set (-70 dBFS by default).

New
- **Soft face** (experimental, Rushes): a frontal face whose eyes stay clearly softer than another area of the picture for at least 3 s (focus on the background?). One picture per second; local face detection (SeetaFace), nothing leaves the computer.
- **Soft focus over the whole shot** (experimental): no sharp area in the whole shot although the picture has texture.
- Command line: `--dump-sharpness` writes the sharpness of every measured frame, area by area (CSV, numbers only), to tune the focus checks.

## 0.5.0 (2026-12-04)

Fixed
- "Picture measurements could not run" on every file on Mac and Windows: the measurements used an FFmpeg filter (cropdetect) that is missing from the LGPL FFmpeg shipped with inspecto. Legal range, saturation, RGB gamut, log look, black and white, repeated lines, interlace, black borders, letterbox and the active picture height of the delivery spec were not checked. The non-black area is now measured with LGPL filters only, with the same result.
- False "Freeze / frame hold" and "Repeated frame" on dark, low-contrast shots that move slowly (camera rushes in H.264 / H.265): the frame-to-frame difference of real movement stayed under the fixed threshold. A repeat must now also be clearly closer to its neighbour than the other frames of the passage are to each other; real freezes and 2:2 cadences are still found.

New
- Timeline: a **Shots** track with the shots found by the analysis and one thumbnail per shot (click a shot to go to it).
- **Analysis range** (Range in / Range out on the timeline): issues outside it, in opening titles or end credits for example, are left out of the list, the verdict and the report. Kept for each file, separate from playback IN and OUT.
- **Corrupted audio samples**: samples far above full scale (over +12 dBFS, seen at the start of phone recordings) are a separate issue, and no longer count as clipping or in the peak, loudness and true peak.
- **Browse** button to add clips (also shown in the empty file list).
- **Isolated near-black frame** (experimental): a near-black frame with grain inserted in a dark shot, darker than both neighbours.

Changed
- Repeated frames, freezes: the issue now starts at the first copy (A-B-B-C: the second B), the frame to replace in an edit.
- A frame identical to the one before, pixel for pixel on the whole picture, is always a repeat, whatever the sensitivity; the sensitivity only applies to nearly identical frames.
- One issue per anomaly: a cadence (24 in 25, retime) covers its whole shot with every repeated frame marked, takes in a lone repeat that follows its rhythm, and is no longer also reported as frames dropped at regular intervals; inserted flat frames (red, grey…) are one issue, no longer also a repeated frame. Three repeats are enough for a cadence when they are exact copies or one per second.
- Progress bar: follows the slowest pass (it no longer waits at 99 % while the picture measurements or the audio finish).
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
