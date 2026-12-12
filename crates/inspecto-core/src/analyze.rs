//! Orchestration : lance les passes d'un fichier en parallèle, rassemble les événements,
//! puis applique les contrôles qui portent sur un lot de fichiers (timecode, prises).

use crate::control::{Control, Meter};
use crate::audio::{self, ChannelSummary, Loudness, Waveform};
use crate::borders::BorderAnalyzer;
use crate::compare::{self, CompareSummary};
use crate::event::{Event, Severity, TcCtx};
use crate::frames;
use crate::probe::{self, MediaInfo};
use crate::profile::{check_of, Profile, ProfileKind};
use crate::sharpness::{self, SharpnessAnalyzer};
use crate::faces;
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

/// Durée d'une étape de l'analyse, pour savoir où passe le temps. Les passes de lecture tournent
/// en parallèle : leurs durées se chevauchent, la plus longue fixe la durée totale.
#[derive(Clone, Debug, Serialize)]
pub struct StepTime {
    pub step: String,
    pub seconds: f64,
    /// Images, cadence de traitement, part du travail d'inspecto et attente de FFmpeg.
    pub detail: String,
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
    /// Plans détectés : (première image, dernière image), relatifs au début du fichier.
    #[serde(default)]
    pub shot_list: Vec<(i64, i64)>,
    /// Zone d'analyse choisie par l'utilisateur (générique exclu, par exemple) : les défauts
    /// entièrement hors zone ne comptent pas. Aucune = tout le fichier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<AnalysisRange>,
    /// Portion lue, si l'analyse n'a pas porté sur tout le fichier : rien n'a été vérifié en dehors.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<AnalysisRange>,
    pub events: Vec<Event>,
    pub stats: Option<StatsSummary>,
    pub audio: Vec<ChannelSummary>,
    pub loudness: Vec<Loudness>,
    pub stream: Option<StreamInfo>,
    pub sharpness: Option<f64>,
    /// Mesures de netteté image par image (CSV), seulement si `sharpness::DUMP` est demandé.
    #[serde(skip)]
    pub sharpness_dump: Option<String>,
    pub detail_ratio: Option<f64>,
    pub compare: Option<CompareSummary>,
    pub seconds: f64,
    /// Durée de chaque étape.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub timings: Vec<StepTime>,
    /// Résultat de la comparaison à la spec de livraison, si le profil en a une.
    pub spec: Option<SpecResult>,
    /// Formes d'onde par piste, pour la timeline (pas dans le JSON). Partagées (`Arc`) : l'interface
    /// copie le rapport à chaque image affichée, pas les crêtes de chaque canal.
    #[serde(skip)]
    pub waveforms: std::sync::Arc<Vec<Waveform>>,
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

    /// Fichier pas encore analysé, seulement lu par ffprobe : sert à le regarder et à choisir la
    /// portion à analyser avant l'analyse.
    pub fn probed(tools: &Tools, path: &Path, profile: ProfileKind) -> anyhow::Result<FileReport> {
        let path = crate::tools::absolute(path);
        let info = probe::probe(tools, &path)?;
        Ok(FileReport { media: Some(info), ..FileReport::empty(&path, profile) })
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
            shot_list: Vec::new(),
            range: None,
            part: None,
            events: Vec::new(),
            stats: None,
            audio: Vec::new(),
            loudness: Vec::new(),
            stream: None,
            sharpness: None,
            sharpness_dump: None,
            detail_ratio: None,
            compare: None,
            seconds: 0.0,
            timings: Vec::new(),
            spec: None,
            waveforms: Default::default(),
        }
    }

    /// Nombre d'événements non ignorés, dans la zone d'analyse, de cette sévérité.
    pub fn count(&self, s: Severity) -> usize {
        self.events.iter().filter(|e| e.severity == s && !e.ignored && self.in_range(e)).count()
    }

    /// Vrai si l'événement touche la zone d'analyse (un événement sur tout le fichier y est
    /// toujours).
    pub fn in_range(&self, e: &Event) -> bool {
        match &self.range {
            Some(r) if e.start_frame >= 0 => e.end_frame >= r.start && e.start_frame <= r.end,
            _ => true,
        }
    }

    /// Change la zone d'analyse et recalcule le verdict.
    /// Une zone qui ne tient plus dans le fichier (fichier remplacé par une version plus courte)
    /// est abandonnée : tout le fichier compte.
    pub fn set_range(&mut self, range: Option<AnalysisRange>) {
        let last = self.total_frames() - 1;
        self.range = range.filter(|z| z.start <= z.end && (last < 0 || z.end <= last));
        self.refresh_verdict();
    }

    /// Nombre d'images du fichier entier (même après l'analyse d'une portion) : compteur du
    /// conteneur, durée, ou images décodées.
    pub fn total_frames(&self) -> i64 {
        let decoded = self.part.as_ref().map(|z| z.start).unwrap_or(0) + self.decoded_frames as i64;
        let announced = self.media.as_ref().and_then(|m| m.main_video().map(|v| v.nb_frames.unwrap_or(0) as i64).max(Some((m.duration_s * m.main_video().map(|v| v.frame_rate).unwrap_or(0.0)).round() as i64))).unwrap_or(0);
        decoded.max(announced)
    }

    /// Copie pour un rapport : seulement les défauts de la zone d'analyse. Ils gardent leur numéro
    /// (celui de l'écran) : le « #12 » noté dans l'appli est le #12 du rapport.
    pub fn for_report(&self) -> FileReport {
        let mut r = self.clone();
        let keep: Vec<bool> = r.events.iter().map(|e| self.in_range(e)).collect();
        let mut k = keep.iter();
        r.events.retain(|_| *k.next().unwrap());
        // Un défaut groupé qui touche la zone garde seulement ses occurrences dans la zone.
        if let Some(z) = &self.range {
            for e in &mut r.events {
                e.occurrences.retain(|(a, b)| *b >= z.start && *a <= z.end);
            }
        }
        r
    }

    fn refresh_verdict(&mut self) {
        if self.verdict != Verdict::Failed {
            let live: Vec<Event> = self.events.iter().filter(|e| self.in_range(e)).cloned().collect();
            self.verdict = verdict(&live);
        }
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
        self.refresh_verdict();
    }
}

/// Zone d'analyse : images (relatives au début du fichier) et TC affichés.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnalysisRange {
    pub start: i64,
    pub end: i64,
    pub tc_in: String,
    pub tc_out: String,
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
    analyze_part(tools, path, profile, reference, None, progress, ctl)
}

/// Analyse d'une portion du fichier seulement : `part` = (première image, dernière image),
/// relatives au début du fichier. Les défauts gardent leurs images et leurs TC du fichier entier.
pub fn analyze_part(
    tools: &Tools,
    path: &Path,
    profile: &Profile,
    reference: Option<&Path>,
    part: Option<(i64, i64)>,
    progress: &(dyn Fn(f32) + Sync),
    ctl: &Control,
) -> FileReport {
    // Certaines passes changent de dossier de travail : tout le monde reçoit un chemin absolu.
    let path = &crate::tools::absolute(path);
    let reference = reference.map(crate::tools::absolute);
    // Une erreur de programmation dans une passe ne doit pas faire tomber tout le lot.
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(tools, path, profile, reference.as_deref(), part, progress, ctl)));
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
    part: Option<(i64, i64)>,
    progress: &(dyn Fn(f32) + Sync),
    ctl: &Control,
) -> anyhow::Result<FileReport> {
    let t0 = Instant::now();
    let info = probe::probe(tools, path)?;
    let times: Mutex<Vec<StepTime>> = Mutex::new(vec![step("File probe", t0.elapsed().as_secs_f64(), String::new())]);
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
    // Portion : toutes les passes lisent de `w0` à la fin de la portion ; elles comptent les images
    // depuis `w0` (TC justes avec `wctx`), décalées à la fin vers les images du fichier.
    let window = part.filter(|(a, b)| *a >= 0 && a <= b).map(|(a, b)| crate::tools::Window { start: a, end: b, rate });
    let win = window.as_ref();
    let w0 = window.map(|w| w.start).unwrap_or(0);
    let wctx = TcCtx { start: start + w0, ..ctx };
    let mut events: Vec<Event> = Vec::new();

    const LUMA: &[&str] = &["decode", "temporal", "single", "dropped", "borders", "sharpness", "faces", "upscale"];
    const STATS: &[&str] = &["legal", "levels", "saturation", "gamut", "bw", "log", "vrep", "interlace", "letterbox", "edit_warning"];
    const AUDIO: &[&str] = &["audio_levels", "silence", "dropouts", "tone"];
    const PROGRAM: &[&str] = &["phase", "loudness", "true_peak"];
    let any = |ids: &[&str]| ids.iter().any(|c| p.on(c));
    let spec = p.spec.as_ref().filter(|_| p.on("spec"));
    let need_luma = any(LUMA) || spec.is_some_and(|s| s.program_on_hour);
    let need_stats = any(STATS) || spec.is_some_and(|s| !s.active_heights.is_empty());
    let need_stream = p.on("stream") || spec.is_some_and(|s| s.video_mbps_min.is_some() || s.video_mbps_max.is_some());

    let (expected, exact) = announced_frames(&info, rate);
    let (expected, exact) = match window {
        // Une portion qui dépasse la fin du fichier s'arrête à la fin.
        Some(w) => ((w.frames() as u64).min(expected.saturating_sub(w0 as u64)).max(1), exact && (w.end as u64) >= expected),
        None => (expected, exact),
    };
    let programs = audio::programs(&info.audio);

    let luma_out = Mutex::new(None);
    let stats_out: Mutex<Option<anyhow::Result<stats::Measurer>>> = Mutex::new(None);
    let idet_out: Mutex<Option<anyhow::Result<Vec<char>>>> = Mutex::new(None);
    let audio_out = Mutex::new(Vec::new());
    let program_out = Mutex::new(Vec::new());
    let stream_out = Mutex::new(None);
    let compare_out = Mutex::new(None);

    // Avancement : une jauge par passe ; la barre suit la plus en retard. La durée vient du
    // conteneur, sinon du nombre d'images annoncé.
    let duration = match window {
        Some(_) => expected as f64 / rate,
        None if info.duration_s > 0.0 => info.duration_s,
        None => expected as f64 / rate,
    };
    let need_audio = !info.audio.is_empty() && (any(AUDIO) || any(PROGRAM));
    // Passe image : en images.
    let picture_m = Meter::new(expected.max(1) as f64);
    let idet_m = Meter::new(duration);
    let stream_m = Meter::new(duration);
    let audio_m: Vec<Meter> = if need_audio { info.audio.iter().map(|_| Meter::new(duration)).collect() } else { Vec::new() };
    let program_m: Vec<[Meter; 2]> = if need_audio && any(PROGRAM) { programs.iter().map(|_| [Meter::new(duration), Meter::new(duration)]).collect() } else { Vec::new() };
    for (g, m) in programs.iter().zip(&program_m) {
        // Une mesure qui ne tournera pas compte comme faite.
        if !(p.on("phase") && g.channels == 2) {
            m[0].done();
        }
        if !(p.on("loudness") || p.on("true_peak")) {
            m[1].done();
        }
    }
    let overall = || -> f32 {
        let mut parts: Vec<f32> = Vec::new();
        if video.is_some() && (need_luma || need_stats) {
            parts.push(picture_m.fraction());
        }
        if video.is_some() && need_stats && duration > 0.0 {
            parts.push(idet_m.fraction());
        }
        if video.is_some() && need_stream && duration > 0.0 {
            parts.push(stream_m.fraction());
        }
        let audio: Vec<f32> = audio_m.iter().chain(program_m.iter().flatten()).map(|m| m.fraction()).collect();
        if !audio.is_empty() && duration > 0.0 {
            parts.push(audio.iter().sum::<f32>() / audio.len() as f32);
        }
        parts.into_iter().fold(1.0f32, f32::min)
    };

    // Visages : une image par seconde, réduite, passée à un fil à part (le détecteur est lent).
    let faces_on = video.is_some() && p.on("faces");
    let face_every = rate.round().max(1.0) as i64;
    let (face_tx, face_rx) = std::sync::mpsc::sync_channel::<FaceJob>(4);
    let face_out: Mutex<Option<Vec<faces::FaceSample>>> = Mutex::new(None);

    std::thread::scope(|s| {
        let mut hs = Vec::new();
        if faces_on {
            let (rx, out) = (face_rx, &face_out);
            let times = &times;
            hs.push(s.spawn(move || {
                let mut fa = faces::FaceAnalyzer::new();
                let (mut busy, mut n) = (0.0, 0);
                while let Ok((f, img, w, h)) = rx.recv() {
                    let t = Instant::now();
                    fa.push(f, &img, w, h);
                    busy += t.elapsed().as_secs_f64();
                    n += 1;
                }
                *out.lock().unwrap() = Some(fa.samples);
                times.lock().unwrap().push(step("Face detection", busy, format!("{n} pictures, {} per picture (detector time only)", per(busy, n))));
            }));
        }
        let face_tx = faces_on.then_some(face_tx);
        if let (Some(v), true) = (&video, need_luma || need_stats) {
            // Entrelacement : seulement si le fichier ne se déclare pas progressif (idet est lent ;
            // un fichier déclaré progressif mais entrelacé n'est plus signalé). Lecture à part.
            if need_stats && p.on("interlace") && v.field_order != "progressive" {
                let (times, idet_out, idet_m) = (&times, &idet_out, &idet_m);
                hs.push(s.spawn(move || {
                    let start = Instant::now();
                    let r = stats::fields(tools, path, container, v, win, ctl, idet_m);
                    idet_m.done();
                    times.lock().unwrap().push(step("Interlace detection (FFmpeg idet)", start.elapsed().as_secs_f64(), String::new()));
                    *idet_out.lock().unwrap() = Some(r);
                }));
            } else {
                idet_m.done();
            }
            let picture_m = &picture_m;
            let setup = PictureSetup {
                tools,
                path,
                container,
                v,
                window: win,
                ctl,
                luma: need_luma,
                stats: need_stats,
                borders: need_luma && p.on("borders"),
                sharpness: need_luma && (p.on("sharpness") || p.on("upscale")),
                screens: p.on("edit_warning"),
                faces: face_tx.map(|tx| (tx, face_every)),
                meter: picture_m,
            };
            let (times, stats_out, luma_out) = (&times, &stats_out, &luma_out);
            hs.push(s.spawn(move || {
                let start = Instant::now();
                let out = picture_pass(setup);
                picture_m.done();
                let wall = start.elapsed().as_secs_f64();
                times.lock().unwrap().push(step("Picture pass (all picture checks)", wall, out.detail(wall, v)));
                if need_stats {
                    *stats_out.lock().unwrap() = Some(match &out.decode {
                        Ok(d) if d.frames > 0 || ctl.cancelled() => Ok(out.measurer),
                        Ok(d) => Err(anyhow::anyhow!("{}", d.errors.first().cloned().unwrap_or_else(|| "no picture decoded".into()))),
                        Err(e) => Err(anyhow::anyhow!("{e}")),
                    });
                }
                if need_luma {
                    *luma_out.lock().unwrap() = Some((out.decode, out.temporal, out.borders, out.sharpness));
                }
            }));
        }
        if need_audio {
            hs.push(s.spawn(|| {
                // Le découpage par fenêtres sert aussi aux formes d'onde : il tourne dès qu'un
                // contrôle audio est coché.
                for (i, a) in info.audio.iter().enumerate() {
                    if ctl.stop_point() {
                        return;
                    }
                    let start = Instant::now();
                    let r = audio::analyze_stream(tools, path, container, a, i, p, &wctx, win, ctl, &audio_m[i]);
                    audio_m[i].done();
                    times.lock().unwrap().push(step(&format!("Audio track {}", i + 1), start.elapsed().as_secs_f64(), String::new()));
                    audio_out.lock().unwrap().push((i, r));
                }
                if any(PROGRAM) {
                    for (g, m) in programs.iter().zip(&program_m) {
                        if ctl.stop_point() {
                            return;
                        }
                        // Échantillons corrompus vus par la passe par flux : à neutraliser avant
                        // loudness et true peak.
                        let corrupted = audio_out.lock().unwrap().iter().any(|(i, r)| {
                            (*i == g.first || Some(*i) == g.second) && r.as_ref().is_ok_and(|r| r.channels.iter().any(|c| c.corrupted_samples > 0))
                        });
                        let g = &audio::Program { scrub: corrupted, ..g.clone() };
                        let start = Instant::now();
                        let r = audio::analyze_program(tools, path, container, g, duration, p, &wctx, win, ctl, [&m[0], &m[1]]);
                        times.lock().unwrap().push(step(&format!("Loudness of {}", g.name().to_lowercase()), start.elapsed().as_secs_f64(), String::new()));
                        m[0].done();
                        m[1].done();
                        program_out.lock().unwrap().push((g.clone(), r));
                    }
                }
            }));
        }
        if let (Some(v), true) = (&video, need_stream) {
            hs.push(s.spawn(|| {
                let start = Instant::now();
                *stream_out.lock().unwrap() = Some(stream::analyze(tools, path, v, win, ctl, &stream_m));
                stream_m.done();
                times.lock().unwrap().push(step("Bitrate and frame types", start.elapsed().as_secs_f64(), String::new()));
            }));
        }
        if let (Some(v), true, Some(rf)) = (&video, p.on("compare"), reference) {
            hs.push(s.spawn(|| {
                let start = Instant::now();
                *compare_out.lock().unwrap() = Some(compare::compare(tools, path, rf, v.width, v.height, p.v("compare.psnr"), &wctx, win, ctl));
                times.lock().unwrap().push(step("Comparison with the source", start.elapsed().as_secs_f64(), String::new()));
            }));
        }
        while hs.iter().any(|h: &std::thread::ScopedJoinHandle<()>| !h.is_finished()) {
            let f = overall();
            progress(f);
            // Lectures finies : dire ce qui tourne encore plutôt que rester muet à 100 %.
            if f >= 0.999 {
                // Le fil des visages est le premier lancé (hs[0]).
                ctl.set_stage(if faces_on && !hs[0].is_finished() { "Face detection" } else if p.on("compare") && reference.is_some() { "Comparison with the source" } else { "Finishing the measurements" });
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        ctl.set_stage("Classifying the results");
    });
    let passes_end = Instant::now();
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
    // Une passe image en échec n'est signalée qu'une fois, même si les mesures en dépendaient aussi.
    let mut picture_failed = false;
    match luma_out.into_inner().unwrap() {
        Some((Err(e), ..)) => {
            events.push(not_run("Picture decoding", &e));
            picture_failed = true;
        }
        Some((Ok(r), ta, ba, sa)) => {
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
                picture_failed = true;
            }
            let t = Instant::now();
            let tr = temporal::analyze(&ta, base, start + w0, temporal::Rate::of(rate));
            times.lock().unwrap().push(step("Temporal classification", t.elapsed().as_secs_f64(), format!("{} shots", tr.shot_count)));
            report.shots = tr.shot_count;
            report.shot_list = tr.shots.clone();
            for e in tr.events {
                if p.on(check_of(&e.check)) {
                    events.push(e);
                }
            }
            if p.on("borders") {
                events.extend(ba.finish(&wctx, r.frames as i64, Severity::Warning));
            }
            report.sharpness = sa.score();
            report.detail_ratio = sa.detail_ratio();
            if sharpness::DUMP.load(std::sync::atomic::Ordering::Relaxed) {
                report.sharpness_dump = Some(sa.dump_csv(&wctx));
            }
            if p.on("sharpness") {
                let rules = sharpness::FocusRules { drop: p.v("sharpness.drop") / 100.0, min_s: p.v("sharpness.min_s"), global_min: p.v("sharpness.global_min") };
                events.extend(sa.focus_events(&tr.shots, &wctx, &rules));
            }
            if let Some(samples) = face_out.lock().unwrap().take() {
                events.extend(faces::events(&samples, &tr.shots, &wctx, face_every, p.v("faces.ratio") / 100.0, p.v("faces.min_s")));
            }
            if p.on("upscale") {
                // Rapport « détail fin / détail moyen » ; mesuré : proxies d'origine 0,37 à 0,45 (dont
                // un plan mou), agrandis 1,5x 0,21 et 2x 0,17 (seuil par défaut dans `profile`).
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
        let fields = match idet_out.into_inner().unwrap() {
            Some(Ok(f)) => Some(f),
            Some(Err(e)) => {
                events.push(not_run("Interlace detection", &e));
                None
            }
            None => None,
        };
        match res.and_then(|me| me.finish(fields)) {
            Ok(frames) => {
                let (ev, sum) = stats::detect(&frames, v, p, &wctx);
                // Bandeau d'analyse : il couvre tout le plan où l'effet est posé, de sa première à
                // sa dernière image. Un synthé (titre, bandeau d'info) entre et sort dans le plan :
                // écarté. Sans découpage en plans (passe luminance absente), gardé.
                let shots = &report.shot_list;
                let whole_shot = |e: &Event| shots.is_empty() || shots.iter().any(|s| (e.start_frame - s.0).abs() <= 2 && (e.end_frame - s.1).abs() <= 2);
                events.extend(ev.into_iter().filter(|e| e.label != "Editing software warning banner" || whole_shot(e)));
                report.stats = Some(sum);
                frame_stats = frames;
            }
            Err(_) if picture_failed => {}
            Err(e) => events.push(not_run("Picture measurements", &e)),
        }
    }
    let mut audio = audio_out.into_inner().unwrap();
    audio.sort_by_key(|(i, _)| *i);
    for (i, r) in audio {
        match r {
            Ok(r) => {
                events.extend(r.events);
                std::sync::Arc::make_mut(&mut report.waveforms).push(r.waveform);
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
                for w in std::sync::Arc::make_mut(&mut report.waveforms).iter_mut().filter(|w| w.track as usize == g.first + 1 || g.second.is_some_and(|b| w.track as usize == b + 1)) {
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
    // Portion : images de la portion -> images du fichier (les TC sont déjà ceux du fichier).
    if w0 > 0 {
        for e in events.iter_mut().filter(|e| e.start_frame >= 0) {
            e.start_frame += w0;
            e.end_frame += w0;
            for o in &mut e.occurrences {
                o.0 += w0;
                o.1 += w0;
            }
        }
        for s in &mut report.shot_list {
            s.0 += w0;
            s.1 += w0;
        }
    }
    if window.is_some() {
        let last = w0 + (report.decoded_frames as i64).max(1) - 1;
        report.part = Some(AnalysisRange { start: w0, end: last, tc_in: ctx.tc(w0), tc_out: ctx.tc(last) });
    }
    if p.on("timecode") {
        events.extend(timecode_checks(&info, base, p.kind, &ctx));
    }
    if let Some(spec) = spec {
        let sf = video.as_ref().map(|v| (1u32 << (stats::measure_format(v).depth - 8)) as f64).unwrap_or(1.0);
        // Images du fichier -> images de la portion lue.
        let luma = |f: i64| {
            let f = f - w0;
            if f < 0 {
                return None;
            }
            analyzer.as_ref().and_then(|a| a.luma(f)).or_else(|| frame_stats.get(f as usize).map(|s| s.yavg / sf))
        };
        let measured = crate::spec::Measured {
            video_mbps: report.stream.as_ref().map(|s| s.video_mbps_avg).filter(|m| *m > 0.0),
            active_height: report.stats.as_ref().and_then(|s| s.active_height),
            luma: &luma,
            frames: w0 + report.decoded_frames.max(frame_stats.len() as u64) as i64,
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
    let mut timings = times.into_inner().unwrap();
    timings.push(step("Results (all checks after reading)", passes_end.elapsed().as_secs_f64(), "temporal classification included".into()));
    timings.push(step("Total", report.seconds, "reading passes run in parallel".into()));
    report.timings = timings;
    progress(1.0);
    Ok(report)
}

/// Réglages de la passe image : une lecture du fichier pour tous les contrôles d'image.
struct PictureSetup<'a> {
    tools: &'a Tools,
    path: &'a Path,
    container: &'a str,
    v: &'a probe::VideoStream,
    window: Option<&'a crate::tools::Window>,
    ctl: &'a Control,
    /// Détecteurs sur la luminance (temporel, bords, netteté, visages).
    luma: bool,
    /// Mesures sur l'image YUV (`stats::Measurer`).
    stats: bool,
    borders: bool,
    sharpness: bool,
    /// Bandeaux et écrans des logiciels de montage (mesures).
    screens: bool,
    /// Visages : une image toutes les `n` envoyée au fil du détecteur.
    faces: Option<(std::sync::mpsc::SyncSender<FaceJob>, i64)>,
    meter: &'a Meter,
}

/// Image réduite envoyée au détecteur de visages : (image, pixels, largeur, hauteur).
type FaceJob = (i64, Vec<u8>, usize, usize);

/// Résultat de la passe image.
struct PictureOut {
    decode: anyhow::Result<frames::DecodeReport>,
    temporal: TemporalAnalyzer,
    borders: BorderAnalyzer,
    sharpness: SharpnessAnalyzer,
    measurer: stats::Measurer,
    times: PassTimes,
}

/// Temps de calcul d'inspecto dans la passe image, en secondes. Mesures, temporel et netteté
/// tournent en même temps : leurs temps se chevauchent.
#[derive(Default)]
struct PassTimes {
    temporal: f64,
    borders: f64,
    sharpness: f64,
    faces: f64,
    /// Temps de l'image entière dans inspecto ; le reste de la passe est l'attente des images.
    own: f64,
}

impl PictureOut {
    /// Détail de la ligne « Picture pass » du minutage.
    fn detail(&self, wall: f64, v: &probe::VideoStream) -> String {
        let (tm, m) = (&self.times, self.measurer.work);
        let frames = self.decode.as_ref().map(|r| r.frames).unwrap_or(0);
        let decoding = if frames::hardware_decode(v).is_some() { "decoding, VideoToolbox requested" } else { "decoding" };
        format!(
            "{frames} frames at {rate}; inspecto {own:.1} s on {cores} cores: temporal {t:.1}, borders {b:.1}, sharpness {s:.1}, faces {f:.1}, levels {levels:.1}, active picture {active:.1}, quarter copy {quarter:.1}, colour (gamut, warnings) {colour:.1} (levels next to active picture, quarter copy and colour, which run one after the other; temporal and sharpness at the same time); waiting for FFmpeg ({decoding}) {wait:.1} s",
            levels = m.levels,
            active = m.active,
            quarter = m.quarter,
            colour = m.colour,
            rate = rate_of(frames, wall),
            own = tm.own,
            cores = frames::workers(),
            t = tm.temporal,
            b = tm.borders,
            s = tm.sharpness,
            f = tm.faces,
            wait = (wall - tm.own).max(0.0),
        )
    }
}

/// Passe image : chaque image décodée passe aux mesures, au temporel et à la netteté (en même
/// temps : ils ne partagent que l'image, en lecture), puis aux bords et aux visages.
fn picture_pass(c: PictureSetup) -> PictureOut {
    let v = c.v;
    let (w, h) = (v.width as usize, v.height as usize);
    let sar = v.sar.split_once(':').and_then(|(a, b)| Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?)).filter(|x| x.is_finite() && *x > 0.0).unwrap_or(1.0);
    let mut ta = TemporalAnalyzer::new(w, h, sar);
    let mut ba = BorderAnalyzer::default();
    let mut sa = SharpnessAnalyzer::default();
    let mut me = stats::Measurer::new(v, c.screens);
    let fk = faces::FaceAnalyzer::factor(w);
    let mut tm = PassTimes::default();
    let decode = frames::for_each_frame(c.tools, c.path, c.container, v, c.window, c.ctl, |n, pic| {
        let f = n as i64;
        let luma = pic.gray;
        let t = Instant::now();
        let ((_, ts), tt) = rayon::join(
            || {
                rayon::join(
                    || {
                        if c.stats {
                            me.push(pic);
                        }
                    },
                    || {
                        let t = Instant::now();
                        if c.sharpness && SharpnessAnalyzer::wants(f) {
                            sa.push(f, luma, w, h);
                        }
                        t.elapsed().as_secs_f64()
                    },
                )
            },
            || {
                let t = Instant::now();
                if c.luma {
                    ta.push(luma);
                }
                t.elapsed().as_secs_f64()
            },
        );
        tm.temporal += tt;
        tm.sharpness += ts;
        let t1 = Instant::now();
        if c.borders && BorderAnalyzer::wants(f) {
            ba.push(f, luma, w, h);
        }
        let t2 = Instant::now();
        tm.borders += (t2 - t1).as_secs_f64();
        if let Some((tx, every)) = &c.faces {
            if f % every == 0 {
                let (img, fw, fh) = faces::FaceAnalyzer::reduce(luma, w, h, fk);
                let _ = tx.send((f, img, fw, fh));
            }
        }
        tm.faces += t2.elapsed().as_secs_f64();
        tm.own += t.elapsed().as_secs_f64();
        if n % 25 == 0 {
            c.meter.at(n as f64);
        }
    });
    PictureOut { decode, temporal: ta, borders: ba, sharpness: sa, measurer: me, times: tm }
}

fn step(name: &str, seconds: f64, detail: String) -> StepTime {
    StepTime { step: name.into(), seconds, detail }
}

/// Cadence de traitement d'une passe, en images par seconde.
fn rate_of(frames: u64, wall: f64) -> String {
    if wall <= 0.0 || frames == 0 {
        return "-".into();
    }
    format!("{:.0} frames/s", frames as f64 / wall)
}

fn per(busy: f64, n: usize) -> String {
    if n == 0 { "-".into() } else { format!("{:.0} ms", 1000.0 * busy / n as f64) }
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
            let frames_field: Option<u32> = tc.rsplit([':', ';']).next().and_then(|f| f.parse().ok());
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
    let tokens: Vec<&str> = stem.split(['_', '-', ' ', '.']).filter(|t| !t.is_empty()).collect();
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
                // Événement sans position : le TC de départ est dans le détail.
                reports[i].events.push(Event::whole(
                    "timecode",
                    Severity::Warning,
                    "Same start timecode and length as another file (duplicate?)",
                    format!("{tc}, also: {}", others.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")),
                ));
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
                    reports[i].events.push(
                        Event::whole("sharpness", Severity::Warning, "Softer than other takes of the same shot", format!("sharpness {:.0} % of {best_name}", s / best * 100.0)).experimental(),
                    );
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
