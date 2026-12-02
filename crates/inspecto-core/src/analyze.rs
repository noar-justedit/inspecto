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
    /// Résultat de la comparaison à la spec de livraison, si le profil en a une.
    pub spec: Option<SpecResult>,
    /// Formes d'onde par piste, pour la timeline (pas dans le JSON).
    #[serde(skip)]
    pub waveforms: Vec<Waveform>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SpecResult {
    pub name: String,
    pub source: String,
    pub compliant: bool,
}

impl FileReport {
    /// Rapport vide d'un fichier analysé, à remplir par les passes.
    pub(crate) fn empty(path: &Path, profile: ProfileKind) -> FileReport {
        FileReport { verdict: Verdict::Ok, error: None, ..FileReport::failed(path, profile, String::new()) }
    }

    /// Rapport d'un fichier qui n'a pas pu être analysé.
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
            spec: None,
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


/// Écart maximal, en secondes, entre deux événements identiques réunis en un seul.
pub const GROUP_GAP_S: f64 = 3.0;

pub fn analyze_file(
    tools: &Tools,
    path: &Path,
    profile: &Profile,
    reference: Option<&Path>,
    progress: &(dyn Fn(f32) + Sync),
    ctl: &Control,
) -> FileReport {
    // Certaines passes changent de dossier de travail : tout le monde reçoit un chemin absolu.
    let path = &crate::tools::absolute(path);
    let reference = reference.map(crate::tools::absolute);
    // Une erreur de programmation dans une passe ne doit pas faire tomber tout le lot.
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(tools, path, profile, reference.as_deref(), progress, ctl)));
    match run {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => FileReport::failed(path, profile.kind, e.to_string()),
        Err(_) => FileReport::failed(path, profile.kind, "internal error during the analysis".into()),
    }
}

/// Nombre d'images annoncé par le fichier, et si ce nombre est exact (compteur du conteneur)
/// ou estimé d'après une durée.
fn announced_frames(info: &MediaInfo, rate: f64) -> (u64, bool) {
    let v = info.main_video();
    if let Some(n) = v.and_then(|v| v.nb_frames).filter(|n| *n > 0) {
        return (n, true);
    }
    // La durée du flux vidéo d'abord : celle du conteneur inclut un son plus long que l'image.
    let secs = v.and_then(|v| v.duration_s).unwrap_or(info.duration_s);
    ((secs * rate).round().max(1.0) as u64, false)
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
    if let Some(v) = &video {
        // Un fichier tronqué peut annoncer une image de taille nulle : rien à décoder.
        anyhow::ensure!(v.width > 0 && v.height > 0, "video stream without dimensions (truncated file?)");
        anyhow::ensure!(v.width <= 16384 && v.height <= 16384, "video frame too large: {}x{}", v.width, v.height);
    }
    let rate = video.as_ref().map(|v| v.frame_rate).filter(|r| *r > 0.0).unwrap_or(25.0);
    let ctx = TcCtx { base, start, rate };
    let container = info.container.as_str();
    let mut events: Vec<Event> = Vec::new();

    const LUMA: &[&str] = &["decode", "temporal", "single", "dropped", "borders", "sharpness", "upscale"];
    const STATS: &[&str] = &["legal", "levels", "saturation", "gamut", "bw", "log", "vrep", "interlace", "letterbox"];
    const AUDIO: &[&str] = &["audio_levels", "silence", "dropouts", "tone"];
    const PROGRAM: &[&str] = &["phase", "loudness", "true_peak"];
    let any = |ids: &[&str]| ids.iter().any(|c| p.on(c));
    let spec = p.spec.as_ref().filter(|_| p.on("spec"));
    let need_luma = any(LUMA) || spec.is_some_and(|s| s.program_on_hour);
    let need_stats = any(STATS) || spec.is_some_and(|s| !s.active_heights.is_empty());
    let need_stream = p.on("stream") || spec.is_some_and(|s| s.video_mbps_min.is_some() || s.video_mbps_max.is_some());

    let (expected, exact) = announced_frames(&info, rate);
    let programs = audio::programs(&info.audio);

    let luma_out = Mutex::new(None);
    let stats_out = Mutex::new(None);
    let audio_out = Mutex::new(Vec::new());
    let program_out = Mutex::new(Vec::new());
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
                let r = frames::for_each_gray_frame(tools, path, container, v, ctl, |n, luma| {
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
                *stats_out.lock().unwrap() = Some(stats::measure(tools, path, container, v, ctl));
            });
        }
        if !info.audio.is_empty() && (any(AUDIO) || any(PROGRAM)) {
            s.spawn(|| {
                // Le découpage par fenêtres sert aussi aux formes d'onde : il tourne dès qu'un
                // contrôle audio est coché.
                for (i, a) in info.audio.iter().enumerate() {
                    if ctl.stop_point() {
                        return;
                    }
                    let r = audio::analyze_stream(tools, path, container, a, i, p, &ctx, ctl);
                    audio_out.lock().unwrap().push((i, r));
                }
                if any(PROGRAM) {
                    for g in &programs {
                        if ctl.stop_point() {
                            return;
                        }
                        let r = audio::analyze_program(tools, path, container, g, info.duration_s, p, &ctx, ctl);
                        program_out.lock().unwrap().push((g.clone(), r));
                    }
                }
            });
        }
        if let (Some(v), true) = (&video, need_stream) {
            s.spawn(|| {
                *stream_out.lock().unwrap() = Some(stream::analyze(tools, path, v, ctl));
            });
        }
        if let (Some(v), true, Some(rf)) = (&video, p.on("compare"), reference) {
            s.spawn(|| {
                *compare_out.lock().unwrap() = Some(compare::compare(tools, path, rf, v.width, v.height, p.v("compare.psnr"), &ctx, ctl));
            });
        }
    });
    if ctl.cancelled() {
        anyhow::bail!("cancelled");
    }

    let mut report = FileReport::empty(path, p.kind);
    // Une passe qui n'a pas pu tourner est une erreur visible : ses contrôles n'ont rien vérifié.
    let not_run = |what: &str, e: &anyhow::Error| ctx.whole("decode", Severity::Error, format!("{what} could not run"), format!("the checks that rely on it verified nothing: {e}"));

    // Sans image ou sans son, les contrôles correspondants ne vérifient rien : on le dit.
    if video.is_none() && (any(LUMA) || any(STATS)) {
        events.push(ctx.whole("decode", Severity::Info, "No video stream", "picture checks skipped"));
    }
    if info.audio.is_empty() && (any(AUDIO) || any(PROGRAM)) {
        let sev = if p.kind == ProfileKind::Master { Severity::Warning } else { Severity::Info };
        events.push(ctx.whole("silence", sev, "No audio stream", "audio checks skipped"));
    }

    let mut analyzer = None;
    match luma_out.into_inner().unwrap() {
        Some((Err(e), ..)) => events.push(not_run("Picture decoding", &e)),
        Some((Ok(r), ta, ba, sa, st)) => {
            report.decoded_frames = r.frames;
            report.decode_errors = r.errors.clone();
            if p.on("decode") {
                if !r.errors.is_empty() {
                    let first: Vec<String> = r.errors.iter().take(3).cloned().collect();
                    let n = if r.errors.len() >= frames::MAX_ERRORS { format!("{}+", frames::MAX_ERRORS) } else { r.errors.len().to_string() };
                    events.push(ctx.whole("decode", Severity::Error, format!("{n} decoding error(s)"), first.join(" | ")));
                }
                if expected > 10 && r.frames + 2 < expected {
                    // Certain seulement si le conteneur compte ses images et que FFmpeg s'est
                    // plaint ; sinon (liste de montage, durée estimée) c'est à vérifier.
                    let sure = exact && !r.errors.is_empty();
                    events.push(ctx.whole(
                        "decode",
                        if sure { Severity::Error } else { Severity::Warning },
                        if sure { "File shorter than announced (truncated?)" } else { "Fewer frames than announced" },
                        format!("{} frames decoded, {} announced{}", r.frames, expected, if exact { "" } else { " (estimated from the duration)" }),
                    ));
                }
            }
            if r.frames == 0 {
                events.push(ctx.whole("decode", Severity::Error, "No picture decoded", "the picture checks verified nothing"));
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
                if let Some(dr) = report.detail_ratio.filter(|dr| *dr < limit) {
                    events.push(
                        ctx.whole("upscale", Severity::Warning, "Picture looks upscaled", format!("very little detail finer than half the resolution (ratio {dr:.2}, threshold {limit:.2})"))
                            .experimental(),
                    );
                }
            }
            analyzer = Some(ta);
        }
        None => {}
    }
    let mut frame_stats = Vec::new();
    if let (Some(res), Some(v)) = (stats_out.into_inner().unwrap(), &video) {
        match res {
            Ok(frames) => {
                let (ev, sum) = stats::detect(&frames, v, p, &ctx);
                events.extend(ev);
                report.stats = Some(sum);
                frame_stats = frames;
            }
            Err(e) => events.push(not_run("Picture measurements", &e)),
        }
    }
    let mut audio = audio_out.into_inner().unwrap();
    audio.sort_by_key(|(i, _)| *i);
    for (i, r) in audio {
        match r {
            Ok(r) => {
                events.extend(r.events);
                report.waveforms.push(r.waveform);
                report.audio.extend(r.channels);
            }
            Err(e) => events.push(not_run(&format!("Audio analysis of track {}", i + 1), &e)),
        }
    }
    for (g, r) in program_out.into_inner().unwrap() {
        match r {
            Ok(r) => {
                events.extend(r.events);
                report.loudness.extend(r.loudness);
                for w in report.waveforms.iter_mut().filter(|w| w.track as usize == g.first + 1 || g.second.is_some_and(|b| w.track as usize == b + 1)) {
                    w.true_peaks = r.true_peaks.clone();
                }
            }
            Err(e) => events.push(not_run(&format!("Loudness and true peak of {}", g.name().to_lowercase()), &e)),
        }
    }
    match stream_out.into_inner().unwrap() {
        Some(Ok(st)) => report.stream = Some(st),
        Some(Err(e)) if p.on("stream") => events.push(not_run("Bitrate analysis", &e)),
        _ => {}
    }
    if let Some(res) = compare_out.into_inner().unwrap() {
        match res {
            Ok((ev, sum)) => {
                events.extend(ev);
                report.compare = Some(sum);
            }
            Err(e) => events.push(ctx.whole("compare", Severity::Warning, "Comparison with the source failed", e.to_string())),
        }
    } else if p.on("compare") && reference.is_none() {
        events.push(ctx.whole("compare", Severity::Info, "No source file chosen", "comparison skipped"));
    }
    if p.on("timecode") {
        events.extend(timecode_checks(&info, base, p.kind, &ctx));
    }
    if let Some(spec) = spec {
        let sf = video.as_ref().map(|v| (1u32 << (stats::measure_format(v).depth - 8)) as f64).unwrap_or(1.0);
        let luma = |f: i64| analyzer.as_ref().and_then(|a| a.luma(f)).or_else(|| frame_stats.get(f as usize).map(|s| s.yavg / sf));
        let measured = crate::spec::Measured {
            video_mbps: report.stream.as_ref().map(|s| s.video_mbps_avg).filter(|m| *m > 0.0),
            active_height: report.stats.as_ref().and_then(|s| s.active_height),
            luma: &luma,
            frames: report.decoded_frames.max(frame_stats.len() as u64) as i64,
        };
        let ev = crate::spec::check(spec, &info, &measured, &ctx);
        report.spec = Some(SpecResult { name: spec.name.clone(), source: spec.source.clone(), compliant: !ev.iter().any(|e| e.severity == Severity::Error) });
        events.extend(ev);
    }

    events.sort_by_key(|e| (e.start_frame, std::cmp::Reverse(e.severity)));
    let events = crate::event::group(events, (GROUP_GAP_S * rate).round() as i64, &ctx);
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
            let len = r.media.as_ref().and_then(|m| m.main_video()).and_then(|v| v.nb_frames).filter(|n| *n > 0).unwrap_or(r.decoded_frames);
            if let (Some(tc), true) = (r.media.as_ref().and_then(|m| m.start_tc.as_ref()), len > 0) {
                seen.entry((tc.clone(), len as i64)).or_default().push(i);
            }
        }
        for ((tc, _), idx) in seen.into_iter().filter(|(_, v)| v.len() > 1) {
            let names: Vec<String> = idx.iter().map(|&i| reports[i].name.clone()).collect();
            for &i in &idx {
                let others: Vec<&String> = idx.iter().filter(|&&j| j != i).map(|&j| &names[idx.iter().position(|&k| k == j).unwrap()]).collect();
                reports[i].events.push(Event {
                    check: "timecode".into(),
                    severity: Severity::Warning,
                    start_frame: -1,
                    end_frame: -1,
                    // Événement sans position : le TC de départ est dans le détail.
                    tc_in: String::new(),
                    tc_out: String::new(),
                    label: "Same start timecode and length as another file (duplicate?)".into(),
                    detail: format!("{tc}, also: {}", others.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")),
                    experimental: false,
                    track: None,
                    channel: None,
                    thumbnail: None,
                    id: 0,
                    ignored: false,
                    occurrences: Vec::new(),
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
                        channel: None,
                        thumbnail: None,
                        id: 0,
                        ignored: false,
                        occurrences: Vec::new(),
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
    // Un dossier et l'un de ses fichiers donnés ensemble : le fichier n'est analysé qu'une fois.
    let mut seen = std::collections::HashSet::new();
    out.retain(|p| seen.insert(crate::tools::absolute(p)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timecode::TcBase;

    #[test]
    fn issue_ignoree_hors_verdict_et_retrouvee() {
        let ctx = TcCtx { base: TcBase { fps: 25, drop: false }, start: 0, rate: 25.0 };
        let mut r = FileReport::empty(Path::new("a.mov"), ProfileKind::Rushes);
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
