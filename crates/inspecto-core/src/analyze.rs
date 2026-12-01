//! Orchestration : lance les passes d'un fichier en parallèle, rassemble les événements,
//! puis applique les contrôles qui portent sur un lot de fichiers (timecode, prises).

use crate::control::Control;
use crate::audio::{self, ChannelSummary, Loudness, Waveform};
use crate::borders::BorderAnalyzer;
use crate::compare::{self, CompareSummary};
use crate::event::{Event, Severity, TcCtx};
use crate::frames::{self, AreaScaler};
use crate::probe::{self, MediaInfo};
use crate::profile::{check_of, Profile, ProfileKind};
use crate::sharpness::SharpnessAnalyzer;
use crate::stats::{self, StatsSummary};
use crate::stream::{self, StreamInfo};
use crate::temporal::{self, TemporalAnalyzer};
use crate::timecode::TcBase;
use crate::tools::Tools;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verdict {
    Ok,
    Check,
    Problem,
    Failed,
}

#[derive(Clone, Debug, Serialize)]
pub struct FileReport {
    pub path: String,
    pub name: String,
    pub profile: ProfileKind,
    pub verdict: Verdict,
    pub error: Option<String>,
    pub media: Option<MediaInfo>,
    pub decoded_frames: u64,
    pub decode_errors: Vec<String>,
    pub shots: usize,
    pub events: Vec<Event>,
    pub stats: Option<StatsSummary>,
    pub audio: Vec<ChannelSummary>,
    pub loudness: Vec<Loudness>,
    pub stream: Option<StreamInfo>,
    pub sharpness: Option<f64>,
    pub detail_ratio: Option<f64>,
    pub compare: Option<CompareSummary>,
    pub seconds: f64,
    /// Formes d'onde par piste, pour la timeline (pas dans le JSON).
    #[serde(skip)]
    pub waveforms: Vec<Waveform>,
}

impl FileReport {
    pub(crate) fn failed(path: &Path, profile: ProfileKind, err: String) -> FileReport {
        FileReport {
            path: path.display().to_string(),
            name: file_name(path),
            profile,
            verdict: Verdict::Failed,
            error: Some(err),
            media: None,
            decoded_frames: 0,
            decode_errors: Vec::new(),
            shots: 0,
            events: Vec::new(),
            stats: None,
            audio: Vec::new(),
            loudness: Vec::new(),
            stream: None,
            sharpness: None,
            detail_ratio: None,
            compare: None,
            seconds: 0.0,
            waveforms: Vec::new(),
        }
    }

    /// Nombre d'événements non ignorés de cette sévérité.
    pub fn count(&self, s: Severity) -> usize {
        self.events.iter().filter(|e| e.severity == s && !e.ignored).count()
    }

    /// Numérote les événements 1, 2, 3… dans l'ordre de la liste.
    pub fn renumber(&mut self) {
        for (i, e) in self.events.iter_mut().enumerate() {
            e.id = i as u32 + 1;
        }
    }

    /// Marque ignorés les événements dont la clé est dans `keys`, puis recalcule le verdict.
    /// Un fichier illisible garde son verdict.
    pub fn apply_ignored(&mut self, keys: &std::collections::BTreeSet<String>) {
        for e in self.events.iter_mut() {
            e.ignored = keys.contains(&e.key());
        }
        if self.verdict != Verdict::Failed {
            self.verdict = verdict(&self.events);
        }
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

/// Verdict : problème si une erreur fiable, à vérifier si un avertissement ou une erreur
/// d'un détecteur expérimental, sinon OK.
/// Les événements ignorés par l'utilisateur ne comptent pas.
pub fn verdict(events: &[Event]) -> Verdict {
    let live = || events.iter().filter(|e| !e.ignored);
    if live().any(|e| e.severity == Severity::Error && !e.experimental) {
        Verdict::Problem
    } else if live().any(|e| e.severity >= Severity::Warning) {
        Verdict::Check
    } else {
        Verdict::Ok
    }
}


pub fn analyze_file(
    tools: &Tools,
    path: &Path,
    profile: &Profile,
    reference: Option<&Path>,
    progress: &(dyn Fn(f32) + Sync),
    ctl: &Control,
) -> FileReport {
    match run(tools, path, profile, reference, progress, ctl) {
        Ok(r) => r,
        Err(e) => FileReport::failed(path, profile.kind, e.to_string()),
    }
}

fn run(
    tools: &Tools,
    path: &Path,
    p: &Profile,
    reference: Option<&Path>,
    progress: &(dyn Fn(f32) + Sync),
    ctl: &Control,
) -> anyhow::Result<FileReport> {
    let t0 = Instant::now();
    let info = probe::probe(tools, path)?;
    let (base, start) = info.tc_origin();
    let video = info.main_video().cloned();
    let rate = video.as_ref().map(|v| v.frame_rate).filter(|r| *r > 0.0).unwrap_or(25.0);
    let ctx = TcCtx { base, start, rate };
    let mut events: Vec<Event> = Vec::new();

    let need_luma = ["decode", "temporal", "single", "dropped", "borders", "sharpness", "upscale"].iter().any(|c| p.on(c));
    let need_stats = ["legal", "levels", "saturation", "gamut", "bw", "log", "vrep", "interlace"].iter().any(|c| p.on(c));
    let need_audio = ["audio_levels", "silence", "dropouts", "phase", "loudness", "tone"].iter().any(|c| p.on(c));

    let expected = video
        .as_ref()
        .and_then(|v| v.nb_frames)
        .filter(|n| *n > 0)
        .unwrap_or_else(|| (info.duration_s * rate).round().max(1.0) as u64);

    let luma_out = Mutex::new(None);
    let stats_out = Mutex::new(None);
    let audio_out = Mutex::new(Vec::new());
    let stream_out = Mutex::new(None);
    let compare_out = Mutex::new(None);

    std::thread::scope(|s| {
        if let (Some(v), true) = (&video, need_luma) {
            s.spawn(|| {
                let (w, h) = (v.width as usize, v.height as usize);
                let st = temporal::Settings::for_profile(&v.codec, p);
                let scaler = AreaScaler::new(w, h, temporal::SMALL_W, temporal::SMALL_H);
                let mut ta = TemporalAnalyzer::new(&st);
                let mut ba = BorderAnalyzer::default();
                let mut sa = SharpnessAnalyzer::default();
                let mut small = Vec::new();
                let (b_on, s_on) = (p.on("borders"), p.on("sharpness") || p.on("upscale"));
                let r = frames::for_each_gray_frame(tools, path, v.width, v.height, ctl, |n, luma| {
                    let f = n as i64;
                    scaler.scale(luma, &mut small);
                    ta.push(&small);
                    if b_on && BorderAnalyzer::wants(f) {
                        ba.push(f, luma, w, h);
                    }
                    if s_on && SharpnessAnalyzer::wants(f) {
                        sa.push(f, luma, w, h);
                    }
                    if n % 25 == 0 {
                        progress((n as f32 / expected as f32).min(1.0));
                    }
                });
                *luma_out.lock().unwrap() = Some((r, ta, ba, sa, st));
            });
        }
        if let (Some(v), true) = (&video, need_stats) {
            s.spawn(|| {
                *stats_out.lock().unwrap() = Some(stats::measure(tools, path, v, ctl));
            });
        }
        if need_audio && !info.audio.is_empty() {
            s.spawn(|| {
                for (i, a) in info.audio.iter().enumerate() {
                    if ctl.stop_point() {
                        break;
                    }
                    let r = audio::analyze_stream(tools, path, a, i, p, &ctx, ctl);
                    audio_out.lock().unwrap().push(r);
                }
            });
        }
        if let (Some(v), true) = (&video, p.on("stream")) {
            s.spawn(|| {
                *stream_out.lock().unwrap() = stream::analyze(tools, path, &v.codec).ok();
            });
        }
        if let (Some(v), true, Some(rf)) = (&video, p.on("compare"), reference) {
            s.spawn(|| {
                *compare_out.lock().unwrap() = Some(compare::compare(tools, path, rf, v.width, v.height, p.v("compare.psnr"), &ctx));
            });
        }
    });
    if ctl.cancelled() {
        anyhow::bail!("cancelled");
    }

    let mut report = FileReport::failed(path, p.kind, String::new());
    report.error = None;

    if let Some((r, ta, ba, sa, st)) = luma_out.into_inner().unwrap() {
        let r = r?;
        report.decoded_frames = r.frames;
        report.decode_errors = r.errors.clone();
        if p.on("decode") {
            if !r.errors.is_empty() {
                let first: Vec<String> = r.errors.iter().take(3).cloned().collect();
                events.push(ctx.whole("decode", Severity::Error, format!("{} decoding error(s)", r.errors.len()), first.join(" | ")));
            }
            if expected > 10 && r.frames + 2 < expected {
                events.push(ctx.whole(
                    "decode",
                    Severity::Error,
                    "File shorter than announced (truncated?)",
                    format!("{} frames decoded, {} announced", r.frames, expected),
                ));
            }
        }
        let tr = temporal::analyze(&ta, &st, rate, base, start);
        report.shots = tr.shot_count;
        for e in tr.events {
            // Un segment sombre est normal sur des rushes (plan de nuit) : seulement en Master.
            if e.check == "temporal.dark_segment" && p.kind == ProfileKind::Rushes {
                continue;
            }
            if p.on(check_of(&e.check)) {
                events.push(e);
            }
        }
        if p.on("borders") {
            events.extend(ba.finish(&ctx, r.frames as i64, Severity::Warning));
        }
        report.sharpness = sa.score();
        report.detail_ratio = sa.detail_ratio();
        if p.on("sharpness") {
            events.extend(sa.focus_drops(&tr.shots, &ctx, p.v("sharpness.drop") / 100.0));
        }
        if p.on("upscale") {
            // Rapport « détail fin / détail moyen » ; mesuré : proxies d'origine 0,37 à 0,45 (dont
            // un plan mou), agrandis 1,5x 0,21 et 2x 0,17. Seuil par défaut 0,28.
            let limit = p.v("upscale.ratio");
            if let Some(dr) = report.detail_ratio {
                if dr < limit {
                    events.push(
                        ctx.whole(
                            "upscale",
                            Severity::Warning,
                            "Picture looks upscaled",
                            format!("very little detail finer than half the resolution (ratio {dr:.2}, threshold {limit:.2})"),
                        )
                        .experimental(),
                    );
                }
            }
        }
    }
    if let (Some(res), Some(v)) = (stats_out.into_inner().unwrap(), &video) {
        let frames = res?;
        let (ev, sum) = stats::detect(&frames, v, p, &ctx);
        events.extend(ev);
        report.stats = Some(sum);
    }
    for r in audio_out.into_inner().unwrap() {
        let r = r?;
        events.extend(r.events);
        report.waveforms.push(r.waveform);
        report.audio.extend(r.channels);
        report.loudness.extend(r.loudness);
    }
    report.stream = stream_out.into_inner().unwrap();
    if let Some(res) = compare_out.into_inner().unwrap() {
        match res {
            Ok((ev, sum)) => {
                events.extend(ev);
                report.compare = Some(sum);
            }
            Err(e) => events.push(ctx.whole("compare", Severity::Warning, "Comparison with the source failed", e.to_string())),
        }
    }
    if p.on("timecode") {
        events.extend(timecode_checks(&info, base, p.kind, &ctx));
    }

    events.sort_by_key(|e| (e.start_frame, std::cmp::Reverse(e.severity)));
    report.verdict = verdict(&events);
    report.events = events;
    report.renumber();
    report.media = Some(info);
    report.seconds = t0.elapsed().as_secs_f64();
    progress(1.0);
    Ok(report)
}

fn timecode_checks(info: &MediaInfo, base: TcBase, kind: ProfileKind, ctx: &TcCtx) -> Vec<Event> {
    let mut ev = Vec::new();
    match &info.start_tc {
        None => ev.push(ctx.whole(
            "timecode",
            if kind == ProfileKind::Rushes { Severity::Warning } else { Severity::Info },
            "No timecode in the file",
            "start TC missing: conform and sync will rely on file names",
        )),
        Some(tc) => {
            let frames_field: Option<u32> = tc.rsplit(|c| c == ':' || c == ';').next().and_then(|f| f.parse().ok());
            if frames_field.map(|f| f >= base.fps).unwrap_or(true) {
                ev.push(ctx.whole("timecode", Severity::Error, "Invalid start timecode", format!("{tc} does not fit {} fps", base.fps)));
            }
            let rate = info.main_video().map(|v| v.frame_rate).unwrap_or(0.0);
            let fractional = (rate - rate.round()).abs() > 0.001;
            if tc.contains(';') && !fractional {
                ev.push(ctx.whole("timecode", Severity::Warning, "Drop-frame timecode on an integer frame rate", format!("{tc} at {rate:.3} fps")));
            }
        }
    }
    ev
}

/// Clé de plan d'un nom de fichier : tout ce qui précède le dernier numéro (la prise).
/// « 50A_03_soft focus » donne « 50A ». Sans numéro de prise : pas de clé.
pub fn take_key(name: &str) -> Option<String> {
    let stem = Path::new(name).file_stem()?.to_string_lossy().to_string();
    let tokens: Vec<&str> = stem.split(|c: char| c == '_' || c == '-' || c == ' ' || c == '.').filter(|t| !t.is_empty()).collect();
    let pos = tokens.iter().rposition(|t| t.len() <= 3 && t.chars().all(|c| c.is_ascii_digit()))?;
    if pos == 0 {
        return None;
    }
    Some(tokens[..pos].join("_").to_lowercase())
}

/// Contrôles sur l'ensemble des fichiers analysés : doublons de timecode, prises plus molles.
pub fn batch_checks(reports: &mut [FileReport], p: &Profile) {
    if p.on("timecode") {
        let mut seen: HashMap<(String, i64), Vec<usize>> = HashMap::new();
        for (i, r) in reports.iter().enumerate() {
            if let (Some(m), Some(v)) = (&r.media, r.media.as_ref().and_then(|m| m.main_video())) {
                if let Some(tc) = &m.start_tc {
                    seen.entry((tc.clone(), v.nb_frames.unwrap_or(0) as i64)).or_default().push(i);
                }
            }
        }
        for ((tc, _), idx) in seen.into_iter().filter(|(_, v)| v.len() > 1) {
            let names: Vec<String> = idx.iter().map(|&i| reports[i].name.clone()).collect();
            for &i in &idx {
                let others: Vec<&String> = names.iter().filter(|n| **n != reports[i].name).collect();
                reports[i].events.push(Event {
                    check: "timecode".into(),
                    severity: Severity::Warning,
                    start_frame: -1,
                    end_frame: -1,
                    tc_in: tc.clone(),
                    tc_out: String::new(),
                    label: "Same start timecode and length as another file (duplicate?)".into(),
                    detail: format!("also: {}", others.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")),
                    experimental: false,
                    track: None,
                    thumbnail: None,
                    id: 0,
                    ignored: false,
                });
            }
        }
    }
    if p.on("sharpness") {
        let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, r) in reports.iter().enumerate() {
            if let (Some(k), Some(_)) = (take_key(&r.name), r.sharpness) {
                groups.entry(k).or_default().push(i);
            }
        }
        for (_, idx) in groups.into_iter().filter(|(_, v)| v.len() > 1) {
            let best = idx.iter().map(|&i| reports[i].sharpness.unwrap()).fold(0.0, f64::max);
            let best_name = idx.iter().find(|&&i| reports[i].sharpness == Some(best)).map(|&i| reports[i].name.clone()).unwrap_or_default();
            for &i in &idx {
                let s = reports[i].sharpness.unwrap();
                if s < 0.6 * best {
                    reports[i].events.push(Event {
                        check: "sharpness".into(),
                        severity: Severity::Warning,
                        start_frame: -1,
                        end_frame: -1,
                        tc_in: String::new(),
                        tc_out: String::new(),
                        label: "Softer than other takes of the same shot".into(),
                        detail: format!("sharpness {:.0} % of {best_name}", s / best * 100.0),
                        experimental: true,
                        track: None,
                        thumbnail: None,
                        id: 0,
                        ignored: false,
                    });
                }
            }
        }
    }
    for r in reports.iter_mut() {
        r.renumber();
        if r.verdict != Verdict::Failed {
            r.verdict = verdict(&r.events);
        }
    }
}

/// Fichiers vidéo d'un dossier (récursif), triés par nom.
pub fn collect_media(paths: &[PathBuf]) -> Vec<PathBuf> {
    const EXT: &[&str] = &["mov", "mp4", "mxf", "mkv", "avi", "m4v", "mts", "m2ts", "ts", "webm", "wav"];
    let mut out = Vec::new();
    fn walk(p: &Path, out: &mut Vec<PathBuf>) {
        if p.is_dir() {
            if let Ok(rd) = std::fs::read_dir(p) {
                let mut v: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
                v.sort();
                for c in v {
                    walk(&c, out);
                }
            }
        } else if p.extension().map(|e| EXT.contains(&e.to_string_lossy().to_lowercase().as_str())).unwrap_or(false)
            && !p.file_name().map(|n| n.to_string_lossy().starts_with("._")).unwrap_or(false)
        {
            out.push(p.to_path_buf());
        }
    }
    for p in paths {
        walk(p, &mut out);
    }
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timecode::TcBase;

    #[test]
    fn issue_ignoree_hors_verdict_et_retrouvee() {
        let ctx = TcCtx { base: TcBase { fps: 25, drop: false }, start: 0, rate: 25.0 };
        let mut r = FileReport::failed(Path::new("a.mov"), ProfileKind::Rushes, String::new());
        r.error = None;
        r.events = vec![ctx.event("single", Severity::Error, 10, 10, "Isolated black frame", ""), ctx.event("levels", Severity::Warning, 20, 40, "Crushed blacks", "")];
        r.renumber();
        r.verdict = verdict(&r.events);
        assert_eq!((r.events[0].id, r.events[1].id), (1, 2));
        assert_eq!(r.verdict, Verdict::Problem);
        // Ignorer l'erreur : il reste un avertissement.
        let keys: std::collections::BTreeSet<String> = [r.events[0].key()].into_iter().collect();
        r.apply_ignored(&keys);
        assert!(r.events[0].ignored && r.verdict == Verdict::Check && r.count(Severity::Error) == 0);
        // Même événement dans une nouvelle analyse : même clé.
        let again = ctx.event("single", Severity::Error, 10, 10, "Isolated black frame", "");
        assert!(keys.contains(&again.key()));
    }

    #[test]
    fn cle_de_prise() {
        assert_eq!(take_key("50A_03_soft focus.mov").as_deref(), Some("50a"));
        assert_eq!(take_key("50A_01.mov").as_deref(), Some("50a"));
        assert_eq!(take_key("A001C003_230101_R1AB.mov").as_deref(), None);
        assert_eq!(take_key("interview.mov"), None);
    }
}
