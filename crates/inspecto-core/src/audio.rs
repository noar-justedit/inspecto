//! Audio : niveaux, saturation, décalage DC, silences, pistes muettes, coupures, son seul
//! (bip, mire), puis phase, loudness et true peak.
//!
//! Chaque flux audio est décodé en flottant 32 bits par FFmpeg et analysé par fenêtres de 100 ms,
//! canal par canal (`analyze_stream`). Phase, loudness et true peak se mesurent sur un
//! programme (`analyze_program`) : un flux, ou deux flux mono voisins réunis en stéréo (fichiers
//! à pistes mono séparées, comme les PAD). La loudness passe par le filtre `ebur128` de FFmpeg ;
//! le true peak est la crête du signal suréchantillonné 4 fois (ITU-R BS.1770).

use crate::control::Control;
use crate::event::{runs, Event, Severity, TcCtx};
use crate::probe::AudioStream;
use crate::profile::Profile;
use crate::tools::Tools;
use serde::Serialize;
use std::io::{BufRead, Read};
use std::path::Path;
use std::process::Stdio;

const WIN_S: f64 = 0.1;

/// Au-delà de cette valeur (+12 dBFS), un échantillon n'est pas un son trop fort mais un
/// échantillon corrompu (vu sur un rush de téléphone : 90 000, soit +99 dBFS, au début du son).
/// Un décodeur avec perte peut légitimement dépasser 1,0 de quelques dB, jamais de 12.
const CORRUPT_LIMIT: f32 = 4.0;

#[derive(Clone, Debug, Default, Serialize)]
pub struct ChannelSummary {
    pub stream: u32,
    pub channel: u32,
    pub peak_dbfs: f64,
    pub rms_dbfs: f64,
    pub dc_offset: f64,
    pub clipped_samples: u64,
    /// Échantillons corrompus (au-delà de +12 dBFS ou non numériques), exclus des autres mesures.
    #[serde(skip_serializing_if = "is_zero")]
    pub corrupted_samples: u64,
    pub silent: bool,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Loudness {
    pub stream: u32,
    /// Pistes mesurées ensemble (« 1 » ou « 1-2 »).
    pub tracks: String,
    pub integrated_lufs: f64,
    pub lra_lu: f64,
    pub short_term_max_lufs: f64,
    pub true_peak_dbtp: f64,
}

impl Loudness {
    /// Vrai si la mesure porte sur la piste `track` (1 = première).
    pub fn covers(&self, track: usize) -> bool {
        self.tracks.split('-').any(|t| t.parse() == Ok(track))
    }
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
    corrupted: u64,
    corrupt_frames: Vec<i64>,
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
        Channel { peak: 0.0, sumsq: 0.0, sum: 0.0, n: 0, clipped: 0, run_clip: 0, clip_frames: Vec::new(), corrupted: 0, corrupt_frames: Vec::new(), win_rms: Vec::new(), win_peak: Vec::new(), win_zc: Vec::new(), w_sumsq: 0.0, w_peak: 0.0, w_zc: 0, w_n: 0, last: 0.0 }
    }
}

/// Crête par fenêtre de 100 ms, pour la timeline (un canal par ligne) et les vumètres (maximum
/// des canaux).
#[derive(Clone, Debug, Default)]
pub struct Waveform {
    /// Piste audio (1 = première).
    pub track: u32,
    /// Début de la première fenêtre, en secondes depuis le début du fichier (analyse d'une
    /// portion seulement).
    pub start_s: f64,
    pub window_s: f64,
    pub peaks: Vec<f32>,
    /// Crête par fenêtre, canal par canal.
    pub channel_peaks: Vec<Vec<f32>>,
    /// True peak par fenêtre (linéaire), si la passe loudness / true peak a tourné.
    pub true_peaks: Vec<f32>,
}

impl Waveform {
    /// Fenêtre qui contient l'instant `t` (secondes depuis le début du fichier) ; `None` avant
    /// le début de la portion analysée.
    pub fn window_at(&self, t: f64) -> Option<usize> {
        let x = (t - self.start_s) / self.window_s;
        (x >= 0.0).then_some(x as usize)
    }
}

pub struct AudioResult {
    pub waveform: Waveform,
    pub events: Vec<Event>,
    pub channels: Vec<ChannelSummary>,
}

/// Analyse un flux audio (index dans la liste des flux audio du fichier).
#[allow(clippy::too_many_arguments)]
pub fn analyze_stream(
    tools: &Tools,
    path: &Path,
    container: &str,
    a: &AudioStream,
    audio_index: usize,
    p: &Profile,
    ctx: &TcCtx,
    window: Option<&crate::tools::Window>,
    ctl: &Control,
    meter: &crate::control::Meter,
) -> anyhow::Result<AudioResult> {
    let ch_n = a.channels.max(1) as usize;
    let rate = a.sample_rate.max(1) as usize;
    let win = (((rate as f64) * WIN_S).round() as usize).max(1);
    let mut child = crate::tools::command(&tools.ffmpeg)
        .args(crate::tools::input_opts(container, window))
        .arg("-i")
        .arg(path)
        .args(["-map", &format!("0:{}", a.index), "-vn", "-f", "f32le", "-acodec", "pcm_f32le", "pipe:1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let err_thread = crate::tools::collect_stderr(child.stderr.take().unwrap(), 20);
    let mut out = child.stdout.take().unwrap();
    let mut chans: Vec<Channel> = (0..ch_n).map(|_| Channel::new()).collect();
    let mut buf = vec![0u8; 4 * ch_n * 4096];
    let mut sample_index: u64 = 0;
    let mut pending: Vec<u8> = Vec::new();
    let mut failure = None;
    loop {
        if ctl.stop_point() {
            break;
        }
        let k = match out.read(&mut buf) {
            Ok(0) => break,
            Ok(k) => k,
            Err(e) => {
                failure = Some(e);
                break;
            }
        };
        pending.extend_from_slice(&buf[..k]);
        meter.at(sample_index as f64 / rate as f64);
        let frame_bytes = 4 * ch_n;
        let usable = pending.len() / frame_bytes * frame_bytes;
        for fr in pending[..usable].chunks_exact(frame_bytes) {
            for (c, ch) in chans.iter_mut().enumerate() {
                let mut x = f32::from_le_bytes([fr[4 * c], fr[4 * c + 1], fr[4 * c + 2], fr[4 * c + 3]]);
                // Échantillon corrompu : compté à part, puis traité comme un silence pour que
                // la crête, le clipping et la forme d'onde ne le prennent pas pour du son.
                if !x.is_finite() || x.abs() > CORRUPT_LIMIT {
                    ch.corrupted += 1;
                    let f = ctx.frame_of_seconds(sample_index as f64 / rate as f64);
                    if ch.corrupt_frames.last() != Some(&f) {
                        ch.corrupt_frames.push(f);
                    }
                    x = 0.0;
                }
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
    if ctl.cancelled() || failure.is_some() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let errors = err_thread.join().unwrap_or_default();
    if let Some(e) = failure {
        return Err(e.into());
    }
    // Une piste qui n'a pas pu être décodée n'est pas une « piste muette ».
    if !ctl.cancelled() && (!status.success() || sample_index == 0) {
        anyhow::bail!("track {}: {}", audio_index + 1, errors.first().cloned().unwrap_or_else(|| "no audio decoded".into()));
    }

    let mut ev = Vec::new();
    let mut sums = Vec::new();
    let win_frame = |w: usize| ctx.frame_of_seconds(w as f64 * WIN_S);
    let name = |c: usize| if ch_n == 1 { format!("Track {}", audio_index + 1) } else { format!("Track {} ch {}", audio_index + 1, c + 1) };

    for (c, ch) in chans.iter().enumerate() {
        let first_event = ev.len();
        let rms = if ch.n > 0 { (ch.sumsq / ch.n as f64).sqrt() } else { 0.0 };
        let dc = if ch.n > 0 { ch.sum / ch.n as f64 } else { 0.0 };
        let max_win = ch.win_rms.iter().cloned().fold(0.0, f64::max);
        // Piste muette : jamais au-dessus du seuil réglable (`silence.muted`, -70 dBFS par défaut) ;
        // sans le contrôle Silence, -70 dBFS sert aux autres contrôles (coupures, bip).
        let muted_db = if p.on("silence") { p.v("silence.muted") } else { -70.0 };
        let silent = db(max_win) < muted_db;
        sums.push(ChannelSummary {
            stream: a.index,
            channel: c as u32 + 1,
            peak_dbfs: db(ch.peak),
            rms_dbfs: db(rms),
            dc_offset: dc,
            clipped_samples: ch.clipped,
            corrupted_samples: ch.corrupted,
            silent,
        });

        if p.on("audio_levels") {
            for (x, y) in runs(&ch.corrupt_frames, (ctx.rate / 2.0) as i64) {
                ev.push(ctx.event("audio_levels", Severity::Error, x, y, format!("{}: corrupted audio samples", name(c)), format!("{} samples far above full scale (over +12 dBFS), ignored by the other audio checks", ch.corrupted)));
            }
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
            let min_w = (p.v("silence.min_s") / WIN_S).round() as i64;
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
        for e in &mut ev[first_event..] {
            e.channel = Some(c as u32 + 1);
        }
    }

    for e in ev.iter_mut() {
        e.track = Some(audio_index as u32 + 1);
    }
    let windows = chans.iter().map(|c| c.win_peak.len()).max().unwrap_or(0);
    let peaks = (0..windows).map(|w| chans.iter().filter_map(|c| c.win_peak.get(w)).fold(0f64, |m, v| m.max(*v)) as f32).collect();
    let channel_peaks = chans.iter().map(|c| c.win_peak.iter().map(|v| *v as f32).collect()).collect();
    let waveform = Waveform { track: audio_index as u32 + 1, start_s: window.map(|w| w.start as f64 / w.rate).unwrap_or(0.0), window_s: WIN_S, peaks, channel_peaks, true_peaks: Vec::new() };
    Ok(AudioResult { waveform, events: ev, channels: sums })
}

/// Programme audio : un flux, ou deux flux mono voisins mesurés ensemble comme une stéréo.
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    /// Position du premier flux dans la liste des flux audio (0 = première piste).
    pub first: usize,
    pub second: Option<usize>,
    /// Index des flux dans le fichier.
    pub streams: Vec<u32>,
    pub sample_rate: u32,
    pub channels: u32,
    /// Remplacer par du silence les échantillons corrompus (vus par la passe par flux) avant de
    /// mesurer loudness, true peak et phase.
    pub scrub: bool,
}

impl Program {
    /// « Track 1 » ou « Tracks 1-2 ».
    pub fn name(&self) -> String {
        match self.second {
            Some(b) => format!("Tracks {}-{}", self.first + 1, b + 1),
            None => format!("Track {}", self.first + 1),
        }
    }

    pub fn tracks(&self) -> String {
        match self.second {
            Some(b) => format!("{}-{}", self.first + 1, b + 1),
            None => (self.first + 1).to_string(),
        }
    }
}

/// Regroupe les flux en programmes : deux flux mono voisins de même fréquence forment une
/// paire stéréo (pistes 1-2, 3-4…), tout autre flux est mesuré seul.
pub fn programs(streams: &[AudioStream]) -> Vec<Program> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < streams.len() {
        let a = &streams[i];
        match streams.get(i + 1) {
            Some(b) if a.channels == 1 && b.channels == 1 && a.sample_rate == b.sample_rate => {
                out.push(Program { first: i, second: Some(i + 1), streams: vec![a.index, b.index], sample_rate: a.sample_rate, channels: 2, scrub: false });
                i += 2;
            }
            _ => {
                out.push(Program { first: i, second: None, streams: vec![a.index], sample_rate: a.sample_rate, channels: a.channels, scrub: false });
                i += 1;
            }
        }
    }
    out
}

pub struct ProgramResult {
    pub events: Vec<Event>,
    pub loudness: Option<Loudness>,
    /// True peak par fenêtre de 100 ms (linéaire).
    pub true_peaks: Vec<f32>,
}

/// Entrée du graphe de filtres pour un programme : le flux, ou les deux flux mono réunis.
fn source(g: &Program) -> String {
    let input = match g.streams.as_slice() {
        [a, b] => format!("[0:{a}][0:{b}]amerge=inputs=2,"),
        s => format!("[0:{}]", s[0]),
    };
    // Même limite que la passe par flux (`CORRUPT_LIMIT`). Seulement si elle en a trouvé :
    // `aeval` est lent.
    if g.scrub {
        format!("{input}aeval=exprs='if(gt(abs(val(ch)),{CORRUPT_LIMIT}),0,val(ch))':c=same[s];[s]")
    } else {
        input
    }
}

/// Phase, loudness et true peak d'un programme.
#[allow(clippy::too_many_arguments)]
pub fn analyze_program(tools: &Tools, path: &Path, container: &str, g: &Program, duration_s: f64, p: &Profile, ctx: &TcCtx, window: Option<&crate::tools::Window>, ctl: &Control, meters: [&crate::control::Meter; 2]) -> anyhow::Result<ProgramResult> {
    let mut ev = Vec::new();
    let name = g.name();

    // Phase : corrélation gauche / droite par fenêtres d'une seconde.
    if p.on("phase") && g.channels == 2 && !ctl.cancelled() {
        let phase = phase_windows(tools, path, container, g, window, ctl, meters[0])?;
        let corr = p.v("phase.correlation");
        let bad: Vec<i64> = phase.iter().enumerate().filter(|(_, v)| **v < corr).map(|(i, _)| i as i64).collect();
        for (x, y) in runs(&bad, 0) {
            let secs = (y - x + 1) as f64;
            if secs >= p.v("phase.min_s") - 1e-9 {
                ev.push(ctx.event("phase", Severity::Warning, ctx.frame_of_seconds(x as f64), ctx.frame_of_seconds((y + 1) as f64) - 1, format!("{name}: out of phase"), format!("left and right channels in opposition for {secs:.0} s")));
            }
        }
    }

    let mut loudness = None;
    let mut true_peaks = Vec::new();
    if (p.on("loudness") || p.on("true_peak")) && !ctl.cancelled() {
        let m = measure_program(tools, path, container, g, window, ctl, meters[1])?;
        if let Some(m) = m {
            let tp_db = db(m.true_peaks.iter().cloned().fold(0f32, f32::max) as f64);
            if p.on("true_peak") {
                let max = p.v("true_peak.max");
                let over: Vec<i64> = m.true_peaks.iter().enumerate().filter(|(_, v)| db(**v as f64) > max + 0.05).map(|(i, _)| i as i64).collect();
                for (x, y) in runs(&over, 2) {
                    let worst = m.true_peaks[x as usize..=y as usize].iter().cloned().fold(0f32, f32::max);
                    ev.push(ctx.event(
                        "true_peak",
                        Severity::Error,
                        ctx.frame_of_seconds(x as f64 * WIN_S),
                        ctx.frame_of_seconds((y + 1) as f64 * WIN_S) - 1,
                        format!("{name}: true peak {:.1} dBTP", db(worst as f64)),
                        format!("above the {max:.1} dBTP maximum"),
                    ));
                }
            }
            // Un programme muet n'a pas de loudness à juger (les pistes muettes sont déjà signalées).
            if p.on("loudness") && m.integrated > -69.0 {
                let rules = p.loudness_rules(duration_s);
                let measure = crate::loudness::Measure { integrated: m.integrated, lra: m.lra, short_term_max: m.short_term_max };
                let verdicts = crate::loudness::judge(&measure, &rules);
                let sev = verdicts.iter().map(|v| v.0).max().unwrap_or(Severity::Info);
                let mut detail = if verdicts.is_empty() {
                    format!("target {:.1} LUFS{}, LRA {:.1} LU, short-term max {:.1} LUFS, true peak {:.1} dBTP", rules.target, if rules.ceiling { " max".to_string() } else { format!(" ±{:.1}", rules.tolerance) }, m.lra, m.short_term_max, tp_db)
                } else {
                    verdicts.iter().map(|v| v.1.clone()).collect::<Vec<_>>().join("; ")
                };
                if let Some(s) = rules.standard {
                    detail.push_str(&format!(" [{}{}]", s.label, if rules.ceiling { ", short form" } else { "" }));
                    if s.dialogue_gated {
                        detail.push_str(" Indicative: this standard is measured on dialogue, inspecto measures the whole programme.");
                    }
                }
                ev.push(ctx.whole("loudness", sev, format!("{name}: loudness {:.1} LUFS", m.integrated), detail));
            }
            loudness = Some(Loudness { stream: g.streams[0], tracks: g.tracks(), integrated_lufs: m.integrated, lra_lu: m.lra, short_term_max_lufs: m.short_term_max, true_peak_dbtp: tp_db });
            true_peaks = m.true_peaks;
        }
    }
    for e in ev.iter_mut() {
        e.track = Some(g.first as u32 + 1);
    }
    Ok(ProgramResult { events: ev, loudness, true_peaks })
}

/// Corrélation gauche / droite, une valeur par seconde de programme.
fn phase_windows(tools: &Tools, path: &Path, container: &str, g: &Program, window: Option<&crate::tools::Window>, ctl: &Control, meter: &crate::control::Meter) -> anyhow::Result<Vec<f64>> {
    let graph = format!("{}asetnsamples=n={}:p=0,aphasemeter=video=0,ametadata=mode=print:key=lavfi.aphasemeter.phase:file=-[o]", source(g), g.sample_rate.max(1));
    let mut child = crate::tools::command(&tools.ffmpeg)
        .args(crate::tools::input_opts(container, window))
        .arg("-i")
        .arg(path)
        .args(["-filter_complex", &graph, "-map", "[o]", "-f", "null", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let err_thread = crate::tools::collect_stderr(child.stderr.take().unwrap(), 20);
    let mut v = Vec::new();
    for line in std::io::BufReader::new(child.stdout.take().unwrap()).lines().map_while(Result::ok) {
        if ctl.stop_point() {
            let _ = child.kill();
            break;
        }
        if let Some(x) = line.strip_prefix("lavfi.aphasemeter.phase=").and_then(|x| x.trim().parse().ok()) {
            v.push(x);
            // Une valeur par seconde (fenêtres d'une seconde).
            meter.at(v.len() as f64);
        }
    }
    let status = child.wait()?;
    let errors = err_thread.join().unwrap_or_default();
    if !ctl.cancelled() && !status.success() {
        anyhow::bail!("{}: phase: {}", g.name(), errors.first().cloned().unwrap_or_default());
    }
    Ok(v)
}

struct ProgramMeasure {
    integrated: f64,
    lra: f64,
    short_term_max: f64,
    true_peaks: Vec<f32>,
}

/// Une seule lecture : `ebur128` mesure la loudness pendant qu'une copie suréchantillonnée
/// 4 fois sort en PCM pour le true peak par fenêtre. `None` si l'analyse a été arrêtée.
fn measure_program(tools: &Tools, path: &Path, container: &str, g: &Program, window: Option<&crate::tools::Window>, ctl: &Control, meter: &crate::control::Meter) -> anyhow::Result<Option<ProgramMeasure>> {
    let tmp = crate::tools::TempDir::new("r128")?;
    let over = g.sample_rate.max(1) as usize * 4;
    let graph = format!("{}asplit=2[a][b];[a]ebur128=metadata=1:framelog=verbose,ametadata=mode=print:key=lavfi.r128.S:file=s.txt[ao];[b]aresample={over}[bo]", source(g));
    let mut child = crate::tools::command(&tools.ffmpeg)
        .current_dir(&tmp.0)
        .args(["-hide_banner", "-nostdin", "-nostats", "-noautorotate"])
        .args(if container.contains("mov") { vec!["-ignore_chapters", "1"] } else { vec![] })
        .args(window.map(|w| w.args().to_vec()).unwrap_or_default())
        .arg("-i")
        .arg(crate::tools::absolute(path))
        .args(["-filter_complex", &graph, "-map", "[ao]", "-f", "null", "-", "-map", "[bo]", "-f", "f32le", "-acodec", "pcm_f32le", "pipe:1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Le résumé de ebur128 est écrit sur stderr : on en garde la fin.
    let err_thread = crate::tools::collect_stderr(child.stderr.take().unwrap(), 4000);
    let ch = g.channels.max(1) as usize;
    let win = (over as f64 * WIN_S).round() as usize * ch;
    let mut out = child.stdout.take().unwrap();
    let mut buf = vec![0u8; 1 << 16];
    let mut pending: Vec<u8> = Vec::new();
    let (mut peaks, mut cur, mut n) = (Vec::new(), 0f32, 0usize);
    let mut failure = None;
    loop {
        if ctl.stop_point() {
            break;
        }
        let k = match out.read(&mut buf) {
            Ok(0) => break,
            Ok(k) => k,
            Err(e) => {
                failure = Some(e);
                break;
            }
        };
        pending.extend_from_slice(&buf[..k]);
        let usable = pending.len() / 4 * 4;
        for s in pending[..usable].chunks_exact(4) {
            let x = f32::from_le_bytes([s[0], s[1], s[2], s[3]]).abs();
            if x > cur {
                cur = x;
            }
            n += 1;
            if n == win {
                peaks.push(cur);
                cur = 0.0;
                n = 0;
            }
        }
        pending.drain(..usable);
        meter.at(peaks.len() as f64 * WIN_S);
    }
    if n > 0 {
        peaks.push(cur);
    }
    if ctl.cancelled() || failure.is_some() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let lines = err_thread.join().unwrap_or_default();
    if let Some(e) = failure {
        return Err(e.into());
    }
    if ctl.cancelled() {
        return Ok(None);
    }
    let txt = lines.join("\n");
    let summary = txt.rsplit("Summary:").next().unwrap_or("");
    let grab = |key: &str| -> Option<f64> {
        summary.lines().find_map(|l| l.trim().strip_prefix(key).and_then(|r| r.split_whitespace().next()).and_then(|x| x.parse().ok()))
    };
    let integrated = match (status.success() && txt.contains("Summary:")).then(|| grab("I:")).flatten() {
        Some(i) => i,
        None => anyhow::bail!("{}: loudness: {}", g.name(), lines.iter().find(|l| !l.contains("Parsed_")).cloned().unwrap_or_else(|| "no measurement".into())),
    };
    let short_term_max = std::fs::File::open(tmp.0.join("s.txt"))
        .map(|f| std::io::BufReader::new(f).lines().map_while(Result::ok).filter_map(|l| l.strip_prefix("lavfi.r128.S=").and_then(|x| x.trim().parse::<f64>().ok())).fold(-120.0, f64::max))
        .unwrap_or(-120.0);
    Ok(Some(ProgramMeasure { integrated, lra: grab("LRA:").unwrap_or(0.0), short_term_max, true_peaks: peaks }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(index: u32, channels: u32) -> AudioStream {
        AudioStream { index, channels, sample_rate: 48000, ..Default::default() }
    }

    #[test]
    fn pistes_mono_reunies_par_paires() {
        // PAD : 8 pistes mono -> 4 programmes stéréo.
        let pad: Vec<AudioStream> = (1..=8).map(|i| st(i, 1)).collect();
        let g = programs(&pad);
        assert_eq!(g.len(), 4);
        assert_eq!((g[0].name(), g[3].tracks(), g[1].streams.clone()), ("Tracks 1-2".to_string(), "7-8".to_string(), vec![3, 4]));
        // Stéréo + mono seul + 5.1 : chacun mesuré seul.
        let g = programs(&[st(1, 2), st(2, 1), st(3, 6)]);
        assert_eq!(g.iter().map(|p| (p.second, p.channels)).collect::<Vec<_>>(), vec![(None, 2), (None, 1), (None, 6)]);
    }
}
