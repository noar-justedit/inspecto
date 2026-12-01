//! Audio : niveaux, saturation, décalage DC, silences, pistes muettes, coupures, phase,
//! son seul (bip, mire) et loudness EBU R128.
//!
//! Chaque flux audio est décodé en flottant 32 bits par FFmpeg et analysé par fenêtres de 100 ms,
//! canal par canal. La loudness passe par le filtre `ebur128` de FFmpeg (référence normalisée).

use crate::control::Control;
use crate::event::{runs, Event, Severity, TcCtx};
use crate::probe::AudioStream;
use crate::profile::Profile;
use crate::tools::Tools;
use serde::Serialize;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;

const WIN_S: f64 = 0.1;

#[derive(Clone, Debug, Default, Serialize)]
pub struct ChannelSummary {
    pub stream: u32,
    pub channel: u32,
    pub peak_dbfs: f64,
    pub rms_dbfs: f64,
    pub dc_offset: f64,
    pub clipped_samples: u64,
    pub silent: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Loudness {
    pub stream: u32,
    pub integrated_lufs: f64,
    pub lra_lu: f64,
    pub true_peak_dbtp: f64,
}

fn db(x: f64) -> f64 {
    if x <= 1e-10 {
        -200.0
    } else {
        20.0 * x.log10()
    }
}

struct Channel {
    peak: f64,
    sumsq: f64,
    sum: f64,
    n: u64,
    clipped: u64,
    run_clip: u32,
    /// Images (au sens vidéo) où une saturation est relevée.
    clip_frames: Vec<i64>,
    /// RMS, crête et passages par zéro de chaque fenêtre de 100 ms.
    win_rms: Vec<f64>,
    win_peak: Vec<f64>,
    win_zc: Vec<u32>,
    w_sumsq: f64,
    w_peak: f64,
    w_zc: u32,
    w_n: usize,
    last: f32,
}

impl Channel {
    fn new() -> Self {
        Channel { peak: 0.0, sumsq: 0.0, sum: 0.0, n: 0, clipped: 0, run_clip: 0, clip_frames: Vec::new(), win_rms: Vec::new(), win_peak: Vec::new(), win_zc: Vec::new(), w_sumsq: 0.0, w_peak: 0.0, w_zc: 0, w_n: 0, last: 0.0 }
    }
}

/// Crête par fenêtre de 100 ms (maximum des canaux), pour la timeline.
#[derive(Clone, Debug, Default)]
pub struct Waveform {
    /// Piste audio (1 = première).
    pub track: u32,
    pub window_s: f64,
    pub peaks: Vec<f32>,
}

pub struct AudioResult {
    pub waveform: Waveform,
    pub events: Vec<Event>,
    pub channels: Vec<ChannelSummary>,
    pub loudness: Option<Loudness>,
}

/// Analyse un flux audio (index dans la liste des flux audio du fichier).
pub fn analyze_stream(
    tools: &Tools,
    path: &Path,
    a: &AudioStream,
    audio_index: usize,
    p: &Profile,
    ctx: &TcCtx,
    ctl: &Control,
) -> anyhow::Result<AudioResult> {
    let ch_n = a.channels.max(1) as usize;
    let rate = a.sample_rate.max(1) as usize;
    let win = ((rate as f64) * WIN_S) as usize;
    let mut child = crate::tools::command(&tools.ffmpeg)
        .args(["-hide_banner", "-nostdin", "-v", "error", "-ignore_chapters", "1", "-i"])
        .arg(path)
        .args(["-map", &format!("0:a:{audio_index}"), "-vn", "-f", "f32le", "-acodec", "pcm_f32le", "pipe:1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut out = child.stdout.take().unwrap();
    let mut chans: Vec<Channel> = (0..ch_n).map(|_| Channel::new()).collect();
    let mut buf = vec![0u8; 4 * ch_n * 4096];
    let mut sample_index: u64 = 0;
    let mut pending: Vec<u8> = Vec::new();
    loop {
        if ctl.stop_point() {
            let _ = child.kill();
            break;
        }
        let k = out.read(&mut buf)?;
        if k == 0 {
            break;
        }
        pending.extend_from_slice(&buf[..k]);
        let frame_bytes = 4 * ch_n;
        let usable = pending.len() / frame_bytes * frame_bytes;
        for fr in pending[..usable].chunks_exact(frame_bytes) {
            for (c, ch) in chans.iter_mut().enumerate() {
                let x = f32::from_le_bytes([fr[4 * c], fr[4 * c + 1], fr[4 * c + 2], fr[4 * c + 3]]);
                let ax = x.abs() as f64;
                ch.peak = ch.peak.max(ax);
                ch.sumsq += ax * ax;
                ch.sum += x as f64;
                ch.n += 1;
                // Saturation : au moins 3 échantillons consécutifs à pleine échelle.
                if ax >= 0.999 {
                    ch.run_clip += 1;
                    if ch.run_clip == 3 {
                        ch.clipped += 1;
                        ch.clip_frames.push(ctx.frame_of_seconds(sample_index as f64 / rate as f64));
                    }
                } else {
                    ch.run_clip = 0;
                }
                if (x >= 0.0) != (ch.last >= 0.0) {
                    ch.w_zc += 1;
                }
                ch.last = x;
                ch.w_sumsq += ax * ax;
                ch.w_peak = ch.w_peak.max(ax);
                ch.w_n += 1;
                if ch.w_n == win {
                    ch.win_rms.push((ch.w_sumsq / win as f64).sqrt());
                    ch.win_peak.push(ch.w_peak);
                    ch.win_zc.push(ch.w_zc);
                    ch.w_sumsq = 0.0;
                    ch.w_peak = 0.0;
                    ch.w_zc = 0;
                    ch.w_n = 0;
                }
            }
            sample_index += 1;
        }
        pending.drain(..usable);
    }
    let _ = child.wait();

    let mut ev = Vec::new();
    let mut sums = Vec::new();
    let win_frame = |w: usize| ctx.frame_of_seconds(w as f64 * WIN_S);
    let name = |c: usize| if ch_n == 1 { format!("Track {}", audio_index + 1) } else { format!("Track {} ch {}", audio_index + 1, c + 1) };

    for (c, ch) in chans.iter().enumerate() {
        let rms = if ch.n > 0 { (ch.sumsq / ch.n as f64).sqrt() } else { 0.0 };
        let dc = if ch.n > 0 { ch.sum / ch.n as f64 } else { 0.0 };
        let max_win = ch.win_rms.iter().cloned().fold(0.0, f64::max);
        let silent = db(max_win) < -70.0;
        sums.push(ChannelSummary {
            stream: a.index,
            channel: c as u32 + 1,
            peak_dbfs: db(ch.peak),
            rms_dbfs: db(rms),
            dc_offset: dc,
            clipped_samples: ch.clipped,
            silent,
        });

        if p.on("audio_levels") {
            for (x, y) in runs(&ch.clip_frames, (ctx.rate / 2.0) as i64) {
                ev.push(ctx.event("audio_levels", Severity::Error, x, y, format!("{}: clipping", name(c)), "samples at full scale"));
            }
            if dc.abs() > p.v("audio_levels.dc") {
                ev.push(ctx.whole("audio_levels", Severity::Warning, format!("{}: DC offset", name(c)), format!("mean {:.3}", dc)));
            }
        }
        if p.on("silence") {
            if silent {
                ev.push(ctx.whole("silence", Severity::Warning, format!("{}: muted track", name(c)), format!("never above {:.0} dBFS", db(max_win))));
                continue;
            }
            let level = p.v("silence.level");
            let quiet: Vec<i64> = ch.win_rms.iter().enumerate().filter(|(_, r)| db(**r) < level).map(|(i, _)| i as i64).collect();
            let min_w = (p.v("silence.min_s") / WIN_S) as i64;
            for (x, y) in runs(&quiet, 1) {
                if y - x + 1 >= min_w {
                    ev.push(ctx.event(
                        "silence",
                        Severity::Info,
                        win_frame(x as usize),
                        win_frame(y as usize + 1) - 1,
                        format!("{}: silence", name(c)),
                        format!("{:.1} s below {:.0} dBFS", (y - x + 1) as f64 * WIN_S, level),
                    ));
                }
            }
        }
        if p.on("dropouts") && !silent {
            // Trou court (500 ms au plus par défaut) dans un signal présent juste avant et juste après.
            let n = ch.win_rms.len();
            let gap_db = p.v("dropouts.level");
            let max_w = (p.v("dropouts.max_ms") / 1000.0 / WIN_S).round() as i64;
            let low: Vec<i64> = (0..n).filter(|&i| db(ch.win_rms[i]) < gap_db).map(|i| i as i64).collect();
            for (x, y) in runs(&low, 0) {
                let len = y - x + 1;
                if len > max_w || x < 3 || (y as usize) + 3 >= n {
                    continue;
                }
                let before = (x as usize - 3..x as usize).map(|i| db(ch.win_rms[i])).fold(-200.0, f64::max);
                let after = (y as usize + 1..y as usize + 4).map(|i| db(ch.win_rms[i])).fold(-200.0, f64::max);
                if before > -40.0 && after > -40.0 {
                    ev.push(ctx.event(
                        "dropouts",
                        Severity::Error,
                        win_frame(x as usize),
                        win_frame(y as usize + 1) - 1,
                        format!("{}: audio dropout", name(c)),
                        format!("{} ms gap in a signal at {:.0} dBFS", len * 100, before.max(after)),
                    ));
                }
            }
        }
        if p.on("tone") && !silent {
            // Son seul : niveau stable, crête/RMS proche d'un sinus (3 dB), fréquence stable, au moins 1 s.
            let n = ch.win_rms.len();
            let tone: Vec<i64> = (1..n)
                .filter(|&i| {
                    let (r, pk) = (ch.win_rms[i], ch.win_peak[i]);
                    let crest = db(pk) - db(r);
                    let zc = ch.win_zc[i] as f64;
                    let zc_prev = ch.win_zc[i - 1] as f64;
                    db(r) > -40.0 && (2.5..=3.6).contains(&crest) && zc > 4.0 && (zc - zc_prev).abs() <= 2.0 && (db(r) - db(ch.win_rms[i - 1])).abs() < 0.5
                })
                .map(|i| i as i64)
                .collect();
            for (x, y) in runs(&tone, 1) {
                if (y - x + 1) as f64 * WIN_S >= p.v("tone.min_s") - 1e-9 {
                    let hz = ch.win_zc[x as usize] as f64 / 2.0 / WIN_S;
                    ev.push(ctx.event(
                        "tone",
                        Severity::Info,
                        win_frame(x as usize),
                        win_frame(y as usize + 1) - 1,
                        format!("{}: test tone", name(c)),
                        format!("about {:.0} Hz at {:.0} dBFS", hz, db(ch.win_rms[x as usize])),
                    ));
                }
            }
        }
    }

    // Phase : corrélation des canaux 1 et 2 d'un flux stéréo, par fenêtres d'une seconde.
    if p.on("phase") && ch_n == 2 {
        if let Ok(phase) = phase_windows(tools, path, audio_index, ctl) {
            let corr = p.v("phase.correlation");
            let bad: Vec<i64> = phase.iter().filter(|(_, v)| *v < corr).map(|(t, _)| ctx.frame_of_seconds(*t)).collect();
            for (x, y) in runs(&bad, ctx.rate as i64) {
                if (y - x) as f64 >= p.v("phase.min_s") * ctx.rate {
                    ev.push(ctx.event("phase", Severity::Warning, x, y, format!("Track {}: out of phase", audio_index + 1), "left and right channels in opposition"));
                }
            }
        }
    }

    // Une piste muette n'a pas de loudness à mesurer (déjà signalée comme muette).
    let all_silent = !sums.is_empty() && sums.iter().all(|c| c.silent);
    let loudness = if p.on("loudness") && !all_silent { loudness(tools, path, audio_index, a.index).ok() } else { None };
    if let Some(l) = &loudness {
        let (target, tolerance, peak_max) = (p.v("loudness.target"), p.v("loudness.tolerance"), p.v("loudness.true_peak"));
        let off = (l.integrated_lufs - target).abs() > tolerance;
        let tp = l.true_peak_dbtp > peak_max;
        let sev = if off || tp { Severity::Error } else { Severity::Info };
        ev.push(ctx.whole(
            "loudness",
            sev,
            format!("Track {}: loudness {:.1} LUFS", audio_index + 1, l.integrated_lufs),
            format!(
                "target {:.0} LUFS ±{:.0}, LRA {:.1} LU, true peak {:.1} dBTP (max {:.0})",
                target, tolerance, l.lra_lu, l.true_peak_dbtp, peak_max
            ),
        ));
    }
    for e in ev.iter_mut() {
        e.track = Some(audio_index as u32 + 1);
    }
    let windows = chans.iter().map(|c| c.win_peak.len()).max().unwrap_or(0);
    let peaks = (0..windows).map(|w| chans.iter().filter_map(|c| c.win_peak.get(w)).fold(0f64, |m, v| m.max(*v)) as f32).collect();
    let waveform = Waveform { track: audio_index as u32 + 1, window_s: WIN_S, peaks };
    Ok(AudioResult { waveform, events: ev, channels: sums, loudness })
}

fn phase_windows(tools: &Tools, path: &Path, idx: usize, _ctl: &Control) -> anyhow::Result<Vec<(f64, f64)>> {
    let out = crate::tools::command(&tools.ffmpeg)
        .args(["-hide_banner", "-nostdin", "-v", "error", "-i"])
        .arg(path)
        .args([
            "-map",
            &format!("0:a:{idx}"),
            "-af",
            "asetnsamples=n=48000:p=0,aphasemeter=video=0,ametadata=mode=print:key=lavfi.aphasemeter.phase:file=-",
            "-f",
            "null",
            "-",
        ])
        .output()?;
    let txt = String::from_utf8_lossy(&out.stdout);
    let mut t = 0.0;
    let mut v = Vec::new();
    for line in txt.lines() {
        if let Some(rest) = line.split("pts_time:").nth(1) {
            t = rest.trim().parse().unwrap_or(t);
        } else if let Some(x) = line.strip_prefix("lavfi.aphasemeter.phase=") {
            if let Ok(x) = x.trim().parse() {
                v.push((t, x));
            }
        }
    }
    Ok(v)
}

fn loudness(tools: &Tools, path: &Path, idx: usize, stream: u32) -> anyhow::Result<Loudness> {
    let out = crate::tools::command(&tools.ffmpeg)
        .args(["-hide_banner", "-nostdin", "-nostats", "-i"])
        .arg(path)
        .args(["-map", &format!("0:a:{idx}"), "-af", "ebur128=peak=true", "-f", "null", "-"])
        .output()?;
    let txt = String::from_utf8_lossy(&out.stderr);
    // Le résumé final suit la ligne « Summary: ».
    let summary = txt.rsplit("Summary:").next().unwrap_or("");
    let grab = |key: &str| -> Option<f64> {
        summary.lines().find_map(|l| {
            let l = l.trim();
            l.strip_prefix(key).and_then(|r| r.split_whitespace().next()).and_then(|x| x.parse().ok())
        })
    };
    Ok(Loudness {
        stream,
        integrated_lufs: grab("I:").ok_or_else(|| anyhow::anyhow!("loudness illisible"))?,
        lra_lu: grab("LRA:").unwrap_or(0.0),
        true_peak_dbtp: grab("Peak:").unwrap_or(0.0),
    })
}
