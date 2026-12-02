//! Anomalies temporelles : images répétées, holds, cadence, images isolées, micro-plans.
//!
//! Portage fidèle du script de Manuel López « QC_RepeatedFrames_GOP_MAD v8.3 » (PowerShell).
//! Principe : chaque image est réduite à 64x36 en gris ; on compare chaque image à la précédente
//! par l'écart moyen absolu (MAD) et la part de pixels qui changent. Les répétitions sont
//! regroupées par plan, puis classées (cadence régulière, hold, isolée).

use crate::event::{Event, Severity};
use crate::timecode::TcBase;
use std::collections::{HashMap, HashSet};

pub const SMALL_W: usize = 64;
pub const SMALL_H: usize = 36;

/// Réglages d'un profil de matériau. Valeurs reprises du script d'origine.
#[derive(Clone, Debug)]
pub struct Settings {
    pub threshold: f64,
    pub pixel_diff_delta: i32,
    pub max_changed_ratio: f64,
    pub weak_cadence_mad_factor: f64,
    pub min_shot_cut_threshold: f64,
    pub min_shot_length: i64,
    pub min_cut_distance: i64,
    pub shot_peak_factor: f64,
    pub max_cadence_seconds: f64,
    pub micro_shot_max_frames: i64,
    pub dark_segment_luma_max: f64,
    pub single_dark_luma_max: f64,
    pub single_bright_luma_min: f64,
    pub single_frame_cut_factor: f64,
    /// Longueur totale (source comprise) à partir de laquelle une répétition est un hold.
    pub hold_min_frames: i64,
    /// Répétition relative : MAD inférieure à cette fraction de la médiane locale.
    pub relative_repeat_factor: f64,
    /// Image sautée : MAD supérieure à ce multiple de la médiane locale, à intervalle régulier.
    pub drop_spike_factor: f64,
}

impl Settings {
    /// Matériau intra propre (ProRes, DNx, RAW) : profil « R / CLEAN » du script.
    pub fn clean() -> Self {
        Settings {
            threshold: 0.03,
            pixel_diff_delta: 3,
            max_changed_ratio: 0.005,
            weak_cadence_mad_factor: 0.75,
            min_shot_cut_threshold: 20.0,
            min_shot_length: 6,
            min_cut_distance: 12,
            shot_peak_factor: 1.35,
            max_cadence_seconds: 2.0,
            micro_shot_max_frames: 3,
            dark_segment_luma_max: 12.0,
            single_dark_luma_max: 8.0,
            single_bright_luma_min: 220.0,
            single_frame_cut_factor: 1.75,
            hold_min_frames: 5,
            relative_repeat_factor: 0.25,
            drop_spike_factor: 1.5,
        }
    }

    /// Matériau à GOP long (H.264, H.265, XAVC-L) : profil « G / GOP » du script.
    pub fn gop() -> Self {
        Settings { threshold: 0.12, max_changed_ratio: 0.02, ..Self::clean() }
    }

    pub fn for_codec(codec: &str) -> Self {
        match codec {
            "h264" | "hevc" | "mpeg2video" | "mpeg4" | "vp9" | "av1" => Self::gop(),
            _ => Self::clean(),
        }
    }

    /// Réglages du matériau, ajustés par ceux du profil (voir `profile::PARAMS`).
    pub fn for_profile(codec: &str, p: &crate::profile::Profile) -> Self {
        let base = Self::for_codec(codec);
        let tol = p.v("temporal.tolerance") / 100.0;
        Settings {
            threshold: base.threshold * tol,
            max_changed_ratio: base.max_changed_ratio * tol,
            hold_min_frames: p.v("temporal.hold_frames").round() as i64,
            single_frame_cut_factor: p.v("single.cut_factor"),
            single_dark_luma_max: p.v("single.dark_luma"),
            single_bright_luma_min: p.v("single.bright_luma"),
            drop_spike_factor: p.v("dropped.spike_factor"),
            ..base
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Diff {
    mad: f64,
    ratio: f64,
}

/// Accumule les images réduites au fil du décodage, puis analyse.
pub struct TemporalAnalyzer {
    prev: Option<Vec<u8>>,
    prev2: Option<Vec<u8>>,
    /// skip[f] = MAD entre l'image f-1 et l'image f+1 (0 si indisponible).
    skip: Vec<f64>,
    /// Écart-type de la luminance de chaque image réduite (image unie si faible).
    std: Vec<f64>,
    /// diffs[k] = comparaison image k+1 / image k.
    diffs: Vec<Diff>,
    luma: Vec<f64>,
    pixel_delta: i32,
}

impl TemporalAnalyzer {
    pub fn new(settings: &Settings) -> Self {
        TemporalAnalyzer { prev: None, prev2: None, skip: Vec::new(), std: Vec::new(), diffs: Vec::new(), luma: Vec::new(), pixel_delta: settings.pixel_diff_delta }
    }

    pub fn push(&mut self, small: &[u8]) {
        let n = small.len() as f64;
        let mean = small.iter().map(|&v| v as f64).sum::<f64>() / n;
        let var = small.iter().map(|&v| (v as f64 - mean).powi(2)).sum::<f64>() / n;
        self.luma.push(mean);
        self.std.push(var.sqrt());
        if let Some(p2) = &self.prev2 {
            let sum: u64 = small.iter().zip(p2.iter()).map(|(a, b)| (*a as i32 - *b as i32).unsigned_abs() as u64).sum();
            self.skip.push(sum as f64 / n);
        } else if self.prev.is_some() {
            self.skip.push(0.0);
        }
        if let Some(prev) = &self.prev {
            let mut sum = 0u64;
            let mut changed = 0u64;
            for (a, b) in small.iter().zip(prev.iter()) {
                let d = (*a as i32 - *b as i32).abs();
                sum += d as u64;
                if d > self.pixel_delta {
                    changed += 1;
                }
            }
            self.diffs.push(Diff { mad: sum as f64 / n, ratio: changed as f64 / n });
        }
        self.prev2 = self.prev.take();
        self.prev = Some(small.to_vec());
    }

    /// MAD entre l'image f-1 et l'image f+1.
    fn skip_mad(&self, f: i64) -> Option<f64> {
        if f < 1 {
            return None;
        }
        // skip[k] est calculé à l'arrivée de l'image k+2 : il concerne l'image du milieu k+1.
        self.skip.get(f as usize).copied().filter(|_| f as usize + 1 < self.luma.len())
    }

    /// Mesures brutes par image, pour le réglage des seuils : (image, MAD, part changée, luma).
    pub fn dump(&self) -> Vec<(i64, f64, f64, f64)> {
        (0..self.frame_count())
            .map(|f| {
                let d = if f >= 1 { self.diffs[(f - 1) as usize] } else { Diff { mad: 0.0, ratio: 0.0 } };
                (f, d.mad, d.ratio, self.luma[f as usize])
            })
            .collect()
    }

    /// Médiane locale des MAD autour de f (f exclu), sur ±`half` images.
    fn local_median(&self, f: i64, half: i64) -> f64 {
        let v: Vec<f64> = ((f - half).max(1)..=(f + half)).filter(|&k| k != f).filter_map(|k| self.mad(k)).collect();
        median(&v)
    }

    pub fn frame_count(&self) -> i64 {
        self.luma.len() as i64
    }

    /// MAD entre l'image `f` et la précédente (images relatives au début du fichier).
    pub fn mad(&self, f: i64) -> Option<f64> {
        if f < 1 {
            return None;
        }
        self.diffs.get((f - 1) as usize).map(|d| d.mad)
    }

    pub fn luma(&self, f: i64) -> Option<f64> {
        self.luma.get(f as usize).copied()
    }
}

#[derive(Clone, Debug)]
struct Shot {
    index: usize,
    start: i64,
    end: i64,
    avg_luma: f64,
}

#[derive(Clone, Debug)]
struct RepeatRun {
    id: usize,
    shot: usize,
    start: i64,
    end: i64,
    total: i64,
    max_mad: f64,
}

#[derive(Clone, Debug)]
struct Cadence {
    shot: usize,
    run_len: i64,
    run_lens: Vec<i64>,
    interval: i64,
    pattern: String,
    start: i64,
    end: i64,
    runs: Vec<RepeatRun>,
    max_mad: f64,
}

impl Cadence {
    fn ids(&self) -> HashSet<usize> {
        self.runs.iter().map(|r| r.id).collect()
    }
}

fn peak_ok(a: &TemporalAnalyzer, f: i64, m: f64, factor: f64) -> bool {
    let prev = a.mad(f - 1).unwrap_or(0.0);
    let next = a.mad(f + 1).unwrap_or(0.0);
    m >= prev * factor && m >= next * factor
}

/// Découpage en plans. `min_len` et `merge_tail` ne s'appliquent qu'au découpage principal ;
/// le découpage brut (micro-plans) accepte des plans d'une image.
fn build_shots(a: &TemporalAnalyzer, cut_thr: f64, min_len: Option<i64>, min_dist: i64, peak: f64) -> Vec<Shot> {
    let last = a.frame_count() - 1;
    let mut shots = Vec::new();
    let mut start = 0i64;
    let mut last_cut: Option<i64> = None;
    for f in 1..=last {
        let m = a.mad(f).unwrap_or(0.0);
        if m < cut_thr || !peak_ok(a, f, m, peak) {
            continue;
        }
        if let Some(ml) = min_len {
            if f - start < ml {
                continue;
            }
        }
        if let Some(lc) = last_cut {
            if f - lc < min_dist {
                continue;
            }
        }
        if f > start {
            shots.push(Shot { index: shots.len() + 1, start, end: f - 1, avg_luma: 0.0 });
            start = f;
            last_cut = Some(f);
        }
    }
    if last >= start {
        let tail = last - start + 1;
        match (min_len, shots.last_mut()) {
            (Some(ml), Some(prev)) if tail < ml => prev.end = last,
            _ => shots.push(Shot { index: shots.len() + 1, start, end: last, avg_luma: 0.0 }),
        }
    }
    for s in shots.iter_mut() {
        let vals: Vec<f64> = (s.start..=s.end).filter_map(|f| a.luma(f)).collect();
        s.avg_luma = if vals.is_empty() { 0.0 } else { vals.iter().sum::<f64>() / vals.len() as f64 };
    }
    shots
}

fn median(v: &[f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = s.len();
    if n % 2 == 1 {
        s[n / 2]
    } else {
        (s[n / 2 - 1] + s[n / 2]) / 2.0
    }
}

fn runs_per_shot(a: &TemporalAnalyzer, st: &Settings, shots: &[Shot]) -> Vec<RepeatRun> {
    // Absolu (script d'origine) ou relatif : une image presque identique à la précédente alors que
    // le reste du plan bouge (grain, léger mouvement) est aussi une répétition.
    let candidate = |f: i64| {
        a.diffs
            .get((f - 1) as usize)
            .map(|d| {
                d.ratio <= st.max_changed_ratio
                    && (d.mad <= st.threshold || {
                        let lm = a.local_median(f, 12);
                        lm >= st.threshold * 4.0 && d.mad <= lm * st.relative_repeat_factor && d.mad <= st.threshold * 5.0
                    })
            })
            .unwrap_or(false)
    };
    let mut runs = Vec::new();
    for shot in shots {
        let cands: Vec<i64> = (shot.start.max(1)..=shot.end).filter(|&f| candidate(f)).collect();
        let mut i = 0;
        while i < cands.len() {
            let mut j = i;
            while j + 1 < cands.len() && cands[j + 1] == cands[j] + 1 {
                j += 1;
            }
            let mads: Vec<f64> = cands[i..=j].iter().filter_map(|&f| a.mad(f)).collect();
            runs.push(RepeatRun {
                id: runs.len() + 1,
                shot: shot.index,
                start: cands[i],
                end: cands[j],
                total: cands[j] - cands[i] + 2,
                max_mad: mads.iter().cloned().fold(0.0, f64::max),
            });
            i = j + 1;
        }
    }
    runs
}

fn cadence_pattern(run_len: i64, interval: i64, fps: i64) -> String {
    if run_len == 2 {
        if (interval - fps).abs() <= 1 {
            "regular cadence around 1 second".into()
        } else if (24..=26).contains(&interval) {
            "24 fps in 25 timeline cadence".into()
        } else {
            "regular cadence / possible retime".into()
        }
    } else if run_len >= 3 {
        "slow retime cadence".into()
    } else {
        "cadence pattern".into()
    }
}

fn cadence_groups(runs: &[RepeatRun], fps: i64, max_frames: i64) -> Vec<Cadence> {
    let tol = 1;
    let mut groups = Vec::new();
    if runs.len() < 3 {
        return groups;
    }
    let mut used: HashSet<usize> = HashSet::new();
    let mut lens: Vec<i64> = Vec::new();
    for r in runs {
        if !lens.contains(&r.total) {
            lens.push(r.total);
        }
    }
    for run_len in lens {
        let mut list: Vec<&RepeatRun> = runs.iter().filter(|r| r.total == run_len).collect();
        list.sort_by_key(|r| r.start);
        if list.len() < 3 {
            continue;
        }
        for i in 0..=(list.len() - 3) {
            if used.contains(&list[i].id) {
                continue;
            }
            let base = list[i + 1].start - list[i].start;
            if base <= 0 || base > max_frames {
                continue;
            }
            let mut cand = vec![list[i].clone()];
            let mut last = list[i].start;
            for r in list.iter().skip(i + 1) {
                let iv = r.start - last;
                if iv > max_frames {
                    break;
                }
                if (iv - base).abs() <= tol {
                    cand.push((*r).clone());
                    last = r.start;
                } else if iv > base + tol {
                    break;
                }
            }
            if cand.len() >= 3 {
                cand.iter().for_each(|c| {
                    used.insert(c.id);
                });
                groups.push(Cadence {
                    shot: cand[0].shot,
                    run_len,
                    run_lens: vec![run_len],
                    interval: base,
                    pattern: cadence_pattern(run_len, base, fps),
                    start: cand[0].start,
                    end: cand.last().unwrap().end,
                    max_mad: cand.iter().map(|c| c.max_mad).fold(0.0, f64::max),
                    runs: cand,
                });
            }
        }
    }
    groups.sort_by_key(|g| g.start);
    groups
}

fn union_runs(a: &[RepeatRun], b: &[RepeatRun]) -> Vec<RepeatRun> {
    let mut seen = HashSet::new();
    let mut v: Vec<RepeatRun> = a.iter().chain(b.iter()).filter(|r| seen.insert(r.id)).cloned().collect();
    v.sort_by_key(|r| r.start);
    v
}

/// Arrondi « au pair le plus proche », comme [math]::Round en PowerShell.
fn round_half_even(x: f64) -> i64 {
    let r = x.round();
    if (x - x.trunc()).abs() == 0.5 && (r as i64) % 2 != 0 {
        (r - x.signum()) as i64
    } else {
        r as i64
    }
}

fn merge_groups(groups: Vec<Cadence>, max_gap: i64) -> Vec<Cadence> {
    let mut out: Vec<Cadence> = Vec::new();
    for g in groups {
        if let Some(cur) = out.last_mut() {
            let ok = cur.shot == g.shot
                && cur.pattern == g.pattern
                && cur.run_len == g.run_len
                && (cur.interval - g.interval).abs() <= 1
                && g.start - cur.end <= max_gap;
            if ok {
                cur.interval = round_half_even((cur.interval + g.interval) as f64 / 2.0);
                cur.end = g.end;
                cur.max_mad = cur.max_mad.max(g.max_mad);
                cur.runs = union_runs(&cur.runs, &g.runs);
                continue;
            }
        }
        out.push(g);
    }
    out
}

fn collapse_families(mut groups: Vec<Cadence>) -> Vec<Cadence> {
    groups.sort_by_key(|g| (g.shot, g.start, g.interval));
    let mut out: Vec<Cadence> = Vec::new();
    for g in groups {
        if let Some(cur) = out.last_mut() {
            let overlap = !(g.start > cur.end + 2 || cur.start > g.end + 2);
            if cur.shot == g.shot && (cur.interval - g.interval).abs() <= 1 && overlap {
                cur.runs = union_runs(&cur.runs, &g.runs);
                let mut lens: Vec<i64> = cur.runs.iter().map(|r| r.total).collect();
                lens.sort();
                lens.dedup();
                if lens.len() > 1 {
                    cur.pattern = "mixed cadence / possible retime".into();
                }
                cur.run_lens = lens;
                cur.interval = round_half_even((cur.interval + g.interval) as f64 / 2.0);
                cur.start = cur.start.min(g.start);
                cur.end = cur.end.max(g.end);
                cur.max_mad = cur.runs.iter().map(|r| r.max_mad).fold(0.0, f64::max);
                continue;
            }
        }
        out.push(g);
    }
    out.sort_by_key(|g| g.start);
    out
}

pub struct TemporalResult {
    pub events: Vec<Event>,
    /// Plans détectés : (première image, dernière image).
    pub shots: Vec<(i64, i64)>,
    pub shot_count: usize,
    pub median_mad: f64,
}

pub fn analyze(a: &TemporalAnalyzer, st: &Settings, fps_real: f64, base: TcBase, start_tc: i64) -> TemporalResult {
    let fps = base.fps as i64;
    let tc = |f: i64| base.format(start_tc + f);
    let mut events = Vec::new();
    if a.frame_count() < 2 {
        return TemporalResult { events, shots: Vec::new(), shot_count: 0, median_mad: 0.0 };
    }
    let all_mad: Vec<f64> = a.diffs.iter().map(|d| d.mad).collect();
    let med = median(&all_mad);
    let shot_thr = st.min_shot_cut_threshold.max(med * 12.0);
    let single_thr = (shot_thr * st.single_frame_cut_factor).max(30.0);
    let micro_thr = (shot_thr * 1.5).max(30.0);

    // Images isolées très sombres ou très claires : forte rupture à l'entrée et à la sortie.
    for f in 1..a.frame_count() {
        let (Some(min), Some(mout), Some(y)) = (a.mad(f), a.mad(f + 1), a.luma(f)) else { continue };
        if min < single_thr || mout < single_thr {
            continue;
        }
        let hint = if y <= st.single_dark_luma_max {
            "Isolated black frame"
        } else if y >= st.single_bright_luma_min {
            "Flash (isolated white frame)"
        } else {
            continue;
        };
        events.push(Event {
            check: "temporal.single_frame".into(),
            severity: Severity::Error,
            start_frame: f,
            end_frame: f,
            tc_in: tc(f),
            tc_out: tc(f),
            label: hint.into(),
            detail: format!("mean luma {y:.1}, change in {min:.1} / out {mout:.1}"),
            experimental: false,
            track: None,
            channel: None,
            thumbnail: None,
            id: 0,
            ignored: false,
            occurrences: Vec::new(),
        });
    }

    // Image étrangère isolée : différente de ses deux voisines, alors que les voisines se ressemblent
    // (image grise, rouge, d'un autre plan). Complète la règle sombre/claire ci-dessus.
    for f in 1..a.frame_count() - 1 {
        let (Some(min), Some(mout), Some(sk)) = (a.mad(f), a.mad(f + 1), a.skip_mad(f)) else { continue };
        if min < shot_thr || mout < shot_thr || sk > 0.25 * min.min(mout) {
            continue;
        }
        if events.iter().any(|e: &Event| e.check == "temporal.single_frame" && e.start_frame == f) {
            continue;
        }
        let (y, sd) = (a.luma(f).unwrap_or(0.0), a.std.get(f as usize).copied().unwrap_or(0.0));
        let label = if sd < 6.0 { "Isolated flat frame (grey, colour)" } else { "Isolated foreign frame" };
        events.push(Event {
            check: "temporal.single_frame".into(),
            severity: Severity::Error,
            start_frame: f,
            end_frame: f,
            tc_in: tc(f),
            tc_out: tc(f),
            label: label.into(),
            detail: format!("mean luma {y:.1}, std dev {sd:.1}, neighbours differ by {sk:.1}"),
            experimental: false,
            track: None,
            channel: None,
            thumbnail: None,
            id: 0,
            ignored: false,
            occurrences: Vec::new(),
        });
    }

    let raw = build_shots(a, micro_thr, None, 1, st.shot_peak_factor);
    for s in raw.iter().filter(|s| s.end - s.start + 1 <= st.micro_shot_max_frames) {
        events.push(Event {
            check: "temporal.micro_shot".into(),
            severity: Severity::Warning,
            start_frame: s.start,
            end_frame: s.end,
            tc_in: tc(s.start),
            tc_out: tc(s.end),
            label: "Very short shot (inserted frame?)".into(),
            detail: format!("{} frame(s), mean luma {:.1}", s.end - s.start + 1, s.avg_luma),
            experimental: false,
            track: None,
            channel: None,
            thumbnail: None,
            id: 0,
            ignored: false,
            occurrences: Vec::new(),
        });
    }

    let shots = build_shots(a, shot_thr, Some(st.min_shot_length), st.min_cut_distance, st.shot_peak_factor);
    for s in shots.iter().filter(|s| s.avg_luma <= st.dark_segment_luma_max) {
        events.push(Event {
            check: "temporal.dark_segment".into(),
            severity: Severity::Info,
            start_frame: s.start,
            end_frame: s.end,
            tc_in: tc(s.start),
            tc_out: tc(s.end),
            label: "Dark segment".into(),
            detail: format!("{} frames, mean luma {:.1}", s.end - s.start + 1, s.avg_luma),
            experimental: false,
            track: None,
            channel: None,
            thumbnail: None,
            id: 0,
            ignored: false,
            occurrences: Vec::new(),
        });
    }

    let runs = runs_per_shot(a, st, &shots);
    let max_cad = 50i64.min((fps_real * st.max_cadence_seconds).round() as i64);
    let weak_max = st.threshold * st.weak_cadence_mad_factor;
    let mut raw_groups = Vec::new();
    for s in &shots {
        let sr: Vec<RepeatRun> = runs.iter().filter(|r| r.shot == s.index).cloned().collect();
        if sr.len() >= 3 {
            raw_groups.extend(cadence_groups(&sr, fps, max_cad));
        }
    }
    let filtered: Vec<Cadence> = raw_groups
        .into_iter()
        .filter(|g| g.runs.len() >= 4 || (g.runs.len() >= 3 && g.max_mad <= weak_max))
        .collect();
    let merged = merge_groups(filtered, (fps_real * 1.5) as i64);
    let cadences = collapse_families(merged);

    let mut in_cadence: HashSet<usize> = HashSet::new();
    for g in &cadences {
        in_cadence.extend(g.ids());
        let lens: Vec<String> = g.run_lens.iter().map(|l| l.to_string()).collect();
        events.push(Event {
            check: "temporal.cadence".into(),
            severity: Severity::Warning,
            start_frame: g.start,
            end_frame: g.end,
            tc_in: tc(g.start),
            tc_out: tc(g.end),
            label: format!("Irregular cadence: {}", g.pattern),
            detail: format!(
                "{} repeats of {} frames, every ~{} frames ({})",
                g.runs.len(),
                lens.join("/"),
                g.interval,
                if g.runs.len() >= 4 { "confirmed" } else { "probable" }
            ),
            experimental: false,
            track: None,
            channel: None,
            thumbnail: None,
            id: 0,
            ignored: false,
            occurrences: Vec::new(),
        });
    }

    // Images sautées à intervalle régulier (ex. 30 i/s posé en 25 : une image sur cinq disparaît).
    // Signe : un pic de mouvement régulier, sans répétition.
    for s in &shots {
        let spikes: Vec<i64> = ((s.start + 1)..=s.end)
            .filter(|&f| {
                let (m, lm) = (a.mad(f).unwrap_or(0.0), a.local_median(f, 6));
                lm >= 0.3 && m >= lm * st.drop_spike_factor && m < shot_thr
            })
            .collect();
        let mut used = vec![false; spikes.len()];
        for i in 0..spikes.len().saturating_sub(3) {
            if used[i] {
                continue;
            }
            let base = spikes[i + 1] - spikes[i];
            // Seuls les écarts des conversions courantes (30->25, 30->24, 60->50) sont retenus.
            if !(4..=6).contains(&base) {
                continue;
            }
            let mut chain = vec![i];
            for j in (i + 1)..spikes.len() {
                // Un pic manqué (mouvement faible) est toléré : écart de 1 à 3 périodes.
                let iv = spikes[j] - spikes[*chain.last().unwrap()];
                if (1..=3).any(|k| (iv - k * base).abs() <= 1) {
                    chain.push(j);
                } else if iv > 3 * base + 1 {
                    break;
                }
            }
            if chain.len() >= 6 {
                chain.iter().for_each(|&k| used[k] = true);
                let (a0, a1) = (spikes[chain[0]], spikes[*chain.last().unwrap()]);
                // Une chaîne contenue dans une autre déjà signalée n'apporte rien.
                if events.iter().any(|e: &Event| e.check == "temporal.dropped_cadence" && e.start_frame <= a0 && e.end_frame >= a1) {
                    continue;
                }
                let hint = if base == 5 && fps == 25 { " (30 fps in 25?)" } else { "" };
                events.push(Event {
                    check: "temporal.dropped_cadence".into(),
                    severity: Severity::Warning,
                    start_frame: a0,
                    end_frame: a1,
                    tc_in: tc(a0),
                    tc_out: tc(a1),
                    label: format!("Frames dropped at regular intervals{hint}"),
                    detail: format!("{} jumps, every ~{} frames", chain.len(), base),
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

    let by_shot: HashMap<usize, Vec<&Cadence>> = cadences.iter().fold(HashMap::new(), |mut m, g| {
        m.entry(g.shot).or_default().push(g);
        m
    });
    for r in runs.iter().filter(|r| !in_cadence.contains(&r.id)) {
        let source = r.start - 1;
        if r.total >= st.hold_min_frames {
            events.push(Event {
                check: "temporal.hold".into(),
                severity: Severity::Error,
                start_frame: source,
                end_frame: r.end,
                tc_in: tc(source),
                tc_out: tc(r.end),
                label: "Freeze / frame hold".into(),
                detail: format!("{} identical frames, max difference {:.4}", r.total, r.max_mad),
                experimental: false,
                track: None,
                channel: None,
                thumbnail: None,
                id: 0,
                ignored: false,
                occurrences: Vec::new(),
            });
        } else {
            let redundant = by_shot
                .get(&r.shot)
                .map(|gs| gs.iter().any(|g| r.start >= g.start - 2 && r.end <= g.end + 2))
                .unwrap_or(false);
            if !redundant {
                events.push(Event {
                    check: "temporal.repeat".into(),
                    severity: Severity::Warning,
                    start_frame: source,
                    end_frame: r.end,
                    tc_in: tc(source),
                    tc_out: tc(r.end),
                    label: if r.total == 2 { "Repeated frame".into() } else { "Short repeated run".into() },
                    detail: format!("{} identical frames, max difference {:.4}", r.total, r.max_mad),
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
    events.sort_by_key(|e| e.start_frame);
    TemporalResult { events, shots: shots.iter().map(|s| (s.start, s.end)).collect(), shot_count: shots.len(), median_mad: med }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(v: u8, noise: u64) -> Vec<u8> {
        // Image texturée qui change à chaque appel (bruit pseudo-aléatoire déterministe).
        (0..SMALL_W * SMALL_H)
            .map(|i| {
                let h = (i as u64).wrapping_mul(2654435761).wrapping_add(noise.wrapping_mul(7919)) % 5;
                v.saturating_add(h as u8)
            })
            .collect()
    }

    #[test]
    fn hold_detecte() {
        let st = Settings::clean();
        let mut a = TemporalAnalyzer::new(&st);
        for i in 0..40u64 {
            let n = if (20..27).contains(&i) { 20 } else { i };
            a.push(&frame(100, n));
        }
        let r = analyze(&a, &st, 25.0, TcBase { fps: 25, drop: false }, 0);
        let h: Vec<_> = r.events.iter().filter(|e| e.check == "temporal.hold").collect();
        assert_eq!(h.len(), 1);
        assert_eq!((h[0].start_frame, h[0].end_frame), (20, 26));
    }

    #[test]
    fn image_noire_isolee() {
        let st = Settings::clean();
        let mut a = TemporalAnalyzer::new(&st);
        for i in 0..30u64 {
            if i == 15 {
                a.push(&vec![0u8; SMALL_W * SMALL_H]);
            } else {
                a.push(&frame(120, i));
            }
        }
        let r = analyze(&a, &st, 25.0, TcBase { fps: 25, drop: false }, 0);
        assert!(r.events.iter().any(|e| e.check == "temporal.single_frame" && e.start_frame == 15));
    }
}
