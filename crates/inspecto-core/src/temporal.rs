//! Anomalies temporelles : images répétées, arrêts sur image, cadences, posterisation, images
//! retirées à intervalle régulier, noir et images isolées.
//!
//! Portage du script de Manuel López « QC_RepeatedFrames_GOP_MAD v11.4 » (DigitalFrozen,
//! déc. 2026), validé par lui sur un long métrage propre (The Hive) et sur un master à défauts
//! (QC_TEST_MASTER). Ses seuils sont fixes : pas de réglage de sensibilité.
//!
//! Principe :
//! - chaque image est réduite en gris à 256 px de large (proportions d'affichage gardées) pour
//!   décider des répétitions, et à 64 × 36 pour le découpage en plans, les motifs périodiques,
//!   le noir et les images isolées ;
//! - une paire d'images est candidate si elle diffère très peu (écart moyen, pire case de 6 × 6,
//!   part de pixels qui changent) ;
//! - une candidate n'est retenue que si elle forme un creux net par rapport aux images voisines
//!   du même plan, si un motif régulier d'au moins 8 cycles la confirme, ou si un bloc cohérent
//!   se détache de ses deux côtés. Une différence faible seule ne suffit jamais : dans un plan
//!   lent, deux images voisines peuvent presque se ressembler sans être une répétition ;
//! - on ne compare jamais à travers une coupe.

use crate::event::{Event, Severity};
use crate::frames::AreaScaler;
use crate::timecode::TcBase;

/// Largeur de l'image de décision.
pub const MAIN_W: usize = 256;
/// Image réduite de 64 × 36 (plans, pics de mouvement, noir).
pub const SMALL_W: usize = 64;
pub const SMALL_H: usize = 36;
const TILE: usize = 6;

/// Décision prise sur une paire d'images (l'image et la précédente).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    NotSelected,
    /// Proche d'une candidate, écartée par la mesure locale (gardée pour l'audit).
    RejectedMotion,
    /// Candidate sans preuve suffisante.
    Uncertain,
    Cut,
    /// Répétition : creux net par rapport aux voisines.
    RepeatVisual,
    /// Idem, images réduites identiques.
    RepeatGrayZero,
    /// Répétition confirmée par un motif régulier.
    RepeatPeriodic,
    /// Répétition dans un bloc cohérent qui se détache de ses voisins.
    RepeatBlock,
}

impl Status {
    pub fn is_repeat(self) -> bool {
        matches!(self, Status::RepeatVisual | Status::RepeatGrayZero | Status::RepeatPeriodic | Status::RepeatBlock)
    }
    /// Nom utilisé dans les fichiers de Manuel (`repeat_status`).
    pub fn name(self) -> &'static str {
        match self {
            Status::NotSelected => "not-selected",
            Status::RejectedMotion => "rejected-motion",
            Status::Uncertain => "uncertain",
            Status::Cut => "cut",
            Status::RepeatVisual => "repeat-visual",
            Status::RepeatGrayZero => "repeat-gray-zero",
            Status::RepeatPeriodic => "repeat-periodic",
            Status::RepeatBlock => "repeat-block",
        }
    }
}

/// Mesures d'une paire d'images (image i+1 comparée à l'image i), sur l'image de 256 px.
#[derive(Clone, Copy, Debug)]
pub struct Pair {
    pub mad: f64,
    /// Pire case de 6 × 6 (écart moyen).
    pub local: f64,
    /// Part des pixels qui changent d'au moins 3.
    pub changed: f64,
    pub cut: bool,
    pub candidate: bool,
    pub status: Status,
    pub context_median: f64,
    pub context_count: usize,
}

impl Pair {
    pub fn new(mad: f64, local: f64, changed: f64) -> Self {
        Pair { mad, local, changed, cut: false, candidate: false, status: Status::NotSelected, context_median: 0.0, context_count: 0 }
    }
    fn block_base(&self) -> bool {
        self.mad <= 0.60 && self.local <= 2.25 && self.changed <= 0.002 && !self.cut
    }
}

/// Image réduite 64 × 36 : moyenne, maximum, noir, uni sombre.
#[derive(Clone, Copy, Debug, Default)]
struct Small {
    /// Luminance moyenne de l'image 64 × 36.
    luma: f64,
    /// Mesures d'uniformité de l'image de 256 px (insertions).
    uni: Uniform,
}

/// Accumule les mesures au fil du décodage.
pub struct TemporalAnalyzer {
    main_scaler: AreaScaler,
    small_scaler: AreaScaler,
    main_h: usize,
    prev_main: Option<Vec<u8>>,
    prev_small: Option<Vec<u8>>,
    main: Vec<u8>,
    small: Vec<u8>,
    /// pairs[i] : image i+1 comparée à l'image i.
    pairs: Vec<Pair>,
    /// legacy[i] : écart moyen 64 × 36 entre l'image i+1 et l'image i.
    legacy: Vec<f64>,
    frames: Vec<Small>,
}

/// Hauteur de l'image de décision : 256 px de large, proportions d'affichage (rapport de pixel
/// compris), arrondie à l'entier.
pub fn main_height(w: usize, h: usize, sar: f64) -> usize {
    let dar = w as f64 * sar / h.max(1) as f64;
    ((MAIN_W as f64 / dar).round() as usize).clamp(2, 2048)
}

impl TemporalAnalyzer {
    pub fn new(src_w: usize, src_h: usize, sar: f64) -> Self {
        let main_h = main_height(src_w, src_h, sar);
        TemporalAnalyzer {
            main_scaler: AreaScaler::new(src_w, src_h, MAIN_W, main_h),
            // La petite image est tirée de celle de 256 px (même moyenne de surface, bien moins
            // de calcul que depuis la pleine résolution).
            small_scaler: AreaScaler::new(MAIN_W, main_h, SMALL_W, SMALL_H),
            main_h,
            prev_main: None,
            prev_small: None,
            main: Vec::new(),
            small: Vec::new(),
            pairs: Vec::new(),
            legacy: Vec::new(),
            frames: Vec::new(),
        }
    }

    /// Ajoute une image en gris 8 bits, pleine résolution.
    pub fn push(&mut self, luma: &[u8]) {
        let mut main = std::mem::take(&mut self.main);
        self.main_scaler.scale(luma, &mut main);
        let mut small = std::mem::take(&mut self.small);
        self.small_scaler.scale(&main, &mut small);
        if let Some(prev) = &self.prev_main {
            self.pairs.push(measure(&main, prev, MAIN_W, self.main_h));
        }
        let n = small.len() as f64;
        let sum: u64 = small.iter().map(|&v| v as u64).sum();
        self.frames.push(Small { luma: sum as f64 / n, uni: Uniform::measure(&main, MAIN_W, self.main_h) });
        if let Some(prev) = &self.prev_small {
            let sd: u64 = small.iter().zip(prev).map(|(a, b)| (*a as i32 - *b as i32).unsigned_abs() as u64).sum();
            self.legacy.push(sd as f64 / n);
        }
        self.main = self.prev_main.replace(main).unwrap_or_default();
        self.small = self.prev_small.replace(small).unwrap_or_default();
    }

    pub fn frame_count(&self) -> i64 {
        self.frames.len() as i64
    }

    /// Luminance moyenne de l'image `f` (image réduite, 0-255).
    pub fn luma(&self, f: i64) -> Option<f64> {
        usize::try_from(f).ok().and_then(|i| self.frames.get(i)).map(|x| x.luma)
    }

}

/// Mesures d'une paire sur l'image de 256 px : écart moyen, pire case de 6 × 6 (les cases de
/// bord de moins de la moitié de la surface sont ignorées), part de pixels qui changent de 3 ou plus.
fn measure(cur: &[u8], prev: &[u8], w: usize, h: usize) -> Pair {
    let (mut total, mut c3, mut local) = (0u64, 0u64, 0.0f64);
    for ty in (0..h).step_by(TILE) {
        let hh = TILE.min(h - ty);
        for tx in (0..w).step_by(TILE) {
            let ww = TILE.min(w - tx);
            let mut ab = 0u64;
            for y in 0..hh {
                let i = (ty + y) * w + tx;
                for (a, b) in cur[i..i + ww].iter().zip(&prev[i..i + ww]) {
                    let d = (*a as i32 - *b as i32).unsigned_abs();
                    ab += d as u64;
                    if d >= 3 {
                        c3 += 1;
                    }
                }
            }
            total += ab;
            let area = ww * hh;
            if area * 2 >= TILE * TILE {
                local = local.max(ab as f64 / area as f64);
            }
        }
    }
    let size = (w * h) as f64;
    Pair::new(total as f64 / size, local, c3 as f64 / size)
}

// ---------------------------------------------------------------------------------------------
// Insertions d'images unies (script 11.6 de Manuel : `MeasureUniform`, `AnomalousInsertions`)
// ---------------------------------------------------------------------------------------------

/// Ton d'une image unie.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tone {
    Black,
    White,
    Solid,
}

/// Mesures d'uniformité d'une image de 256 px en gris : moyenne, extrêmes, écart type, moyennes
/// la plus basse et la plus haute des cases de 6 × 6 (cases de bord comprises, à leur taille).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Uniform {
    pub mean: f64,
    pub min: u8,
    pub max: u8,
    pub sd: f64,
    pub tile_lo: f64,
    pub tile_hi: f64,
    /// Noir strict.
    pub black: bool,
    /// Noir toléré (presque noir).
    pub flat: bool,
    /// Image unie (noir strict ou toléré, blanc, autre ton), sinon `None`.
    pub kind: Option<Tone>,
}

impl Uniform {
    /// Mesure une image (`w` × `h`, gris 8 bits).
    pub fn measure(img: &[u8], w: usize, h: usize) -> Uniform {
        let (mut min, mut max, mut sum, mut sq) = (255u8, 0u8, 0u64, 0u64);
        let (mut lo, mut hi) = (255.0f64, 0.0f64);
        for ty in (0..h).step_by(TILE) {
            let hh = TILE.min(h - ty);
            for tx in (0..w).step_by(TILE) {
                let ww = TILE.min(w - tx);
                let mut ts = 0u64;
                for y in 0..hh {
                    let i = (ty + y) * w + tx;
                    for &v in &img[i..i + ww] {
                        ts += v as u64;
                        sq += (v as u64) * (v as u64);
                        min = min.min(v);
                        max = max.max(v);
                    }
                }
                sum += ts;
                let tm = ts as f64 / (ww * hh) as f64;
                lo = lo.min(tm);
                hi = hi.max(tm);
            }
        }
        let size = (w * h).max(1) as f64;
        let mean = sum as f64 / size;
        let sd = (sq as f64 / size - mean * mean).max(0.0).sqrt();
        Uniform::classify(mean, min, max, sd, lo, hi)
    }

    /// Classe une image d'après ses mesures (seuils du script 11.6).
    pub fn classify(mean: f64, min: u8, max: u8, sd: f64, tile_lo: f64, tile_hi: f64) -> Uniform {
        let black = mean <= 5.0 && max <= 12 && sd <= 2.5 && tile_hi <= 8.0;
        let flat = !black && mean <= 22.0 && max <= 40 && sd <= 5.0 && tile_hi - tile_lo <= 8.0;
        let uniform = sd <= 5.0 && tile_hi - tile_lo <= 8.0 && max.saturating_sub(min) <= 24;
        let kind = if black || flat {
            Some(Tone::Black)
        } else if uniform {
            Some(if mean >= 233.0 { Tone::White } else { Tone::Solid })
        } else {
            None
        };
        Uniform { mean, min, max, sd, tile_lo, tile_hi, black, flat, kind }
    }

    fn black_candidate(&self) -> bool {
        self.black || self.flat
    }
}

/// Insertion retenue : images (relatives), ton, moyennes, flancs.
#[derive(Clone, Debug, PartialEq)]
pub struct Insertion {
    pub start: i64,
    pub end: i64,
    pub tone: Tone,
    pub avg: f64,
    pub max: u8,
    /// Noir toléré (presque noir) dans l'insertion.
    pub near: bool,
    pub before: f64,
    pub after: f64,
    pub in_mad: f64,
    pub out_mad: f64,
}

/// Flanc d'un noir (script 11.5, inchangé en 11.6) : montée nette de la luminance vers l'image
/// voisine, comparée à la médiane d'au plus 3 images non noires de ce côté.
#[allow(clippy::too_many_arguments)]
fn black_flank(u: &[Uniform], edge: usize, step: isize, peak: f64, min_drop: f64, max_ratio: f64, min_mad: f64, edge_mad: f64) -> bool {
    let adjacent = u[edge].mean;
    if adjacent - peak < min_drop || peak > max_ratio * adjacent || edge_mad < min_mad {
        return false;
    }
    let mut context = Vec::new();
    let mut i = edge as isize;
    for _ in 0..3 {
        if i < 0 || i >= u.len() as isize || u[i as usize].black_candidate() {
            break;
        }
        context.push(u[i as usize].mean);
        i += step;
    }
    let med = median(&context);
    adjacent - peak >= 0.65 * (med - peak).max(0.0)
}

/// Flanc d'un autre ton : le changement d'entrée (ou de sortie) dépasse 12 et vaut au moins
/// 1,5 fois la médiane d'au plus 3 changements plus loin de ce côté (disparition de la structure,
/// même à luminance moyenne égale).
fn uniform_flank(mads: &[f64], n: usize, edge: usize, step: isize, edge_mad: f64) -> bool {
    if edge_mad < 12.0 {
        return false;
    }
    let mut context = Vec::new();
    let mut i = edge as isize;
    for _ in 0..3 {
        let j = i + step;
        if j < 0 || j >= n as isize {
            break;
        }
        context.push(mads[i.min(j) as usize]);
        i += step;
    }
    context.is_empty() || edge_mad >= 1.5 * median(&context)
}

/// Insertions d'images unies (`AnomalousInsertions`). `mads[i]` : écart moyen entre les images
/// i et i+1 (image de 256 px). Rend les insertions retenues et l'état de chaque image, avec les
/// mots du fichier `_insertions.csv` du script.
pub fn insertions(u: &[Uniform], mads: &[f64]) -> (Vec<Insertion>, Vec<&'static str>) {
    let n = u.len();
    let mut status: Vec<&'static str> = u
        .iter()
        .map(|x| if x.black { "strict-black-candidate" } else if x.flat { "black-candidate" } else if x.kind.is_some() { "uniform-candidate" } else { "spatial-reject" })
        .collect();
    let mut out = Vec::new();
    let mut f = 0usize;
    while f < n {
        let Some(kind) = u[f].kind else {
            f += 1;
            continue;
        };
        let a = f;
        let first = u[f].mean;
        let (mut sum, mut peak, mut max, mut near) = (0.0f64, 0.0f64, 0u8, false);
        // Un ton uni reste groupé tant que sa moyenne reste à 8 de la première image ; un noir
        // n'est jamais coupé en morceaux.
        while f < n && u[f].kind == Some(kind) && (kind == Tone::Black || (u[f].mean - first).abs() <= 8.0) {
            sum += u[f].mean;
            peak = peak.max(u[f].mean);
            max = max.max(u[f].max);
            near |= u[f].flat;
            f += 1;
        }
        let len = f - a;
        let st = if a == 0 || f == n {
            "range-edge"
        } else if len > if kind == Tone::Black && !near { 10 } else { 2 } {
            "duration-reject"
        } else {
            let (in_mad, out_mad) = (mads[a - 1], mads[f - 1]);
            let ok = if kind == Tone::Black {
                let min_drop = if near { 20.0 } else if len <= 2 { 5.0 } else { 12.0 };
                let ratio = if near { 0.50 } else if len <= 2 { 0.25 } else { 0.15 };
                black_flank(u, a - 1, -1, peak, min_drop, ratio, min_drop, in_mad) && black_flank(u, f, 1, peak, min_drop, ratio, min_drop, out_mad)
            } else {
                let mut ok = uniform_flank(mads, n, a - 1, -1, in_mad) && uniform_flank(mads, n, f, 1, out_mad);
                // Un passage progressif d'un ton uni à un autre n'est pas une insertion.
                if u[a - 1].kind.is_some() && u[f].kind.is_some() {
                    let center = sum / len as f64;
                    if (u[a - 1].mean - center) * (u[f].mean - center) <= 0.0 {
                        ok = false;
                    }
                }
                ok
            };
            if ok {
                out.push(Insertion {
                    start: a as i64,
                    end: f as i64 - 1,
                    tone: kind,
                    avg: sum / len as f64,
                    max,
                    near,
                    before: u[a - 1].mean,
                    after: u[f].mean,
                    in_mad,
                    out_mad,
                });
                "accepted"
            } else {
                "context-reject"
            }
        };
        for x in &mut status[a..f] {
            *x = st;
        }
    }
    (out, status)
}

fn median(v: &[f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    let n = s.len();
    if n % 2 == 1 {
        s[n / 2]
    } else {
        (s[n / 2 - 1] + s[n / 2]) / 2.0
    }
}

// ---------------------------------------------------------------------------------------------
// Plans
// ---------------------------------------------------------------------------------------------

/// Découpage prudent en plans sur l'écart 64 × 36 : pic au-dessus du seuil et 1,35 fois plus
/// fort que ses deux voisins ; plans d'au moins 6 images, coupes espacées d'au moins 12 images ;
/// un dernier bout de moins de 6 images rejoint le plan précédent.
pub fn build_shots(legacy: &[f64], frames: i64, threshold: f64) -> Vec<(i64, i64)> {
    let (min_len, min_dist, factor) = (6i64, 12i64, 1.35);
    let last = frames - 1;
    let mut shots = Vec::new();
    let mut start = 0i64;
    let mut last_cut: Option<i64> = None;
    for (i, &d) in legacy.iter().enumerate() {
        if d < threshold {
            continue;
        }
        let prev = if i > 0 { legacy[i - 1] } else { 0.0 };
        let next = legacy.get(i + 1).copied().unwrap_or(0.0);
        if d < prev * factor || d < next * factor {
            continue;
        }
        let cut = i as i64 + 1;
        if cut - start < min_len || last_cut.is_some_and(|c| cut - c < min_dist) {
            continue;
        }
        if cut > start {
            shots.push((start, cut - 1));
            start = cut;
            last_cut = Some(cut);
        }
    }
    if last >= start {
        match shots.last_mut() {
            Some(prev) if last - start + 1 < min_len => prev.1 = last,
            _ => shots.push((start, last)),
        }
    }
    shots
}

// ---------------------------------------------------------------------------------------------
// Décision par paire
// ---------------------------------------------------------------------------------------------

/// Le creux [a, b) se détache-t-il de ses deux flancs du même plan (2 à 6 paires de chaque
/// côté, médianes ≥ 0,10, pic ≤ 20 % de chacune) ? Au bord d'un plan, seule une égalité exacte
/// des images réduites peut s'appuyer sur le flanc disponible.
fn contrast_block(m: &[Pair], lo: usize, hi: usize, a: usize, b: usize) -> bool {
    let left: Vec<f64> = (a.saturating_sub(6).max(lo)..a).map(|j| m[j].mad).collect();
    let right: Vec<f64> = (b..hi.min(b + 6)).map(|j| m[j].mad).collect();
    let peak = (a..b).map(|j| m[j].mad).fold(0.0, f64::max);
    let (x, y) = (median(&left), median(&right));
    if left.len() >= 2 && right.len() >= 2 {
        return x.min(y) >= 0.10 && peak <= 0.20 * x.min(y);
    }
    peak == 0.0 && (left.len() >= 2 || right.len() >= 2) && (left.is_empty() || x >= 0.10) && (right.is_empty() || y >= 0.10)
}

/// Décision commune (script 11.4, `Decide`) sur chaque plan. `shots` en images ; la paire
/// d'indice i compare l'image i+1 à l'image i.
pub fn decide(m: &mut [Pair], shots: &[(i64, i64)], fps: i64) {
    for &(s, e) in shots {
        let (lo, hi) = (s as usize, (e as usize).min(m.len()));
        if lo > 0 && lo - 1 < m.len() {
            m[lo - 1].cut = true;
            m[lo - 1].status = Status::Cut;
        }
        let mut candidates = Vec::new();
        for i in lo..hi {
            let g: Vec<f64> = (i.saturating_sub(6).max(lo)..=(i + 6).min(hi - 1)).filter(|&j| j != i).map(|j| m[j].mad).collect();
            let p = &mut m[i];
            p.context_count = g.len();
            p.context_median = median(&g);
            p.candidate = p.mad <= 0.60 && p.local <= 1.50 && p.changed <= 0.002;
            if !p.candidate {
                p.status = if p.mad <= 0.75 && p.changed <= 0.004 && p.local <= 3.0 { Status::RejectedMotion } else { Status::NotSelected };
                continue;
            }
            candidates.push(i);
            let c = contrast_block(m, lo, hi, i, i + 1);
            let p = &mut m[i];
            p.status = if !c {
                Status::Uncertain
            } else if p.mad == 0.0 {
                Status::RepeatGrayZero
            } else {
                Status::RepeatVisual
            };
        }
        // Blocs de candidates consécutives : comparés à l'extérieur, pas à leurs propres copies.
        let mut a = lo;
        while a < hi {
            if !m[a].candidate {
                a += 1;
                continue;
            }
            let mut b = a + 1;
            while b < hi && m[b].candidate {
                b += 1;
            }
            if b - a > 1 && contrast_block(m, lo, hi, a, b) {
                for p in &mut m[a..b] {
                    p.status = if p.mad == 0.0 { Status::RepeatGrayZero } else { Status::RepeatVisual };
                }
            }
            a = b;
        }
        // Preuve faible validée seulement par 8 cycles consécutifs d'une seule phase basse.
        if hi <= lo {
            continue;
        }
        let max_period = (2 * fps as usize).min((hi - lo) / 8);
        for period in 2..=max_period {
            let mut good = vec![false; hi - lo];
            for &i in &candidates {
                if i + period > hi {
                    continue;
                }
                let low = m[i].mad;
                let others: Vec<f64> = (i + 1..i + period).map(|j| m[j].mad).collect();
                let min = others.iter().copied().fold(f64::MAX, f64::min);
                let med = median(&others);
                good[i - lo] = min > 0.0 && med >= 0.10 && low <= 0.90 * min && low <= 0.80 * med;
            }
            for phase in 0..period {
                let mut j = phase;
                while j < good.len() {
                    if !good[j] {
                        j += period;
                        continue;
                    }
                    let first = j;
                    while j < good.len() && good[j] {
                        j += period;
                    }
                    if (j - first) / period < 8 {
                        continue;
                    }
                    for k in (first..j).step_by(period) {
                        if m[lo + k].status == Status::Uncertain {
                            m[lo + k].status = Status::RepeatPeriodic;
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Motifs périodiques (sur l'écart 64 × 36)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhaseKind {
    Poster,
    Drop,
}

/// Secteur périodique : de `start` à `end` (images), période, phase du pic de mouvement
/// (image d'arrivée modulo la période).
#[derive(Clone, Copy, Debug)]
pub struct PhaseSector {
    pub start: i64,
    pub end: i64,
    pub period: i64,
    pub phase: i64,
    pub cycles: i64,
    pub score: f64,
    pub support: f64,
    pub high: f64,
    pub low: f64,
    pub kind: PhaseKind,
}

impl PhaseSector {
    pub fn is_poster(&self) -> bool {
        self.kind != PhaseKind::Drop
    }
}

/// Garde les hypothèses les plus fortes sans chevauchement (secteurs longs et bien soutenus
/// d'abord, la plus petite période à égalité).
fn keep_best(mut shot: Vec<PhaseSector>) -> Vec<PhaseSector> {
    shot.sort_by(|x, y| {
        let sx = (x.end - x.start + 1) as f64 * x.score;
        let sy = (y.end - y.start + 1) as f64 * y.score;
        sy.total_cmp(&sx).then(x.period.cmp(&y.period))
    });
    let mut keep: Vec<PhaseSector> = Vec::new();
    for x in shot {
        if !keep.iter().any(|y| x.start <= y.end && y.start <= x.end) {
            keep.push(x);
        }
    }
    keep
}

/// Images retirées à intervalle régulier (ex. 30 → 25 i/s) : un pic de mouvement qui revient.
fn evaluate_drop(lm: &[f64], a: i64, p: i64, cycles: i64) -> Option<PhaseSector> {
    let v = |j: i64, c: i64| lm[(a + c * p + j - 1) as usize];
    let med: Vec<f64> = (0..p).map(|j| median(&(0..cycles).map(|c| v(j, c)).collect::<Vec<_>>())).collect();
    let mut peak = 0usize;
    for j in 1..p as usize {
        if med[j] > med[peak] {
            peak = j;
        }
    }
    let lows: Vec<f64> = (0..p as usize).filter(|&j| j != peak).map(|j| med[j]).collect();
    let (low, high) = (median(&lows), med[peak]);
    let max_low = lows.iter().copied().fold(0.0, f64::max);
    if low < 0.20 || high < 0.45 || high < 1.55 * low || high < 1.30 * max_low || high > 3.5 * low {
        return None;
    }
    let mut supported = 0;
    for c in 0..cycles {
        let other: Vec<f64> = (0..p).filter(|&j| j as usize != peak).map(|j| v(j, c)).collect();
        let mx = other.iter().copied().fold(0.0, f64::max);
        let b = median(&other);
        let vp = v(peak as i64, c);
        if b >= 0.10 && vp >= 1.40 * b && vp >= 1.12 * mx && vp <= 4.0 * b && vp < 20.0 {
            supported += 1;
        }
    }
    if (supported as f64) < (cycles as f64 * 0.75).ceil() {
        return None;
    }
    let s = supported as f64 / cycles as f64;
    Some(PhaseSector { start: a - 1, end: a + cycles * p - 1, period: p, phase: (a + peak as i64) % p, cycles, score: s * (high / low).min(2.5), support: s, high, low, kind: PhaseKind::Drop })
}

fn scan_drops(lm: &[f64], shots: &[(i64, i64)], fps: i64) -> Vec<PhaseSector> {
    let periods: &[i64] = match fps {
        24 => &[4, 24],
        25 => &[5],
        _ => &[],
    };
    let mut all = Vec::new();
    for &(s, e) in shots {
        let (lo, hi) = (s + 1, e);
        let mut shot = Vec::new();
        for &p in periods {
            let cycles = 8.min((hi - lo + 1) / p);
            if cycles < 6 {
                continue;
            }
            let last = hi - cycles * p + 1;
            let mut found = Vec::new();
            let mut a = lo;
            loop {
                if let Some(x) = evaluate_drop(lm, a, p, cycles) {
                    found.push(x);
                }
                if a >= last {
                    break;
                }
                a = (a + 4 * p).min(last);
            }
            // Fenêtres qui se touchent avec la même phase absolue : réunies, sans combler de trou.
            let mut merged: Vec<PhaseSector> = Vec::new();
            for x in found {
                if let Some(prev) = merged.iter_mut().rev().find(|m| m.phase == x.phase && x.start <= m.end) {
                    prev.end = prev.end.max(x.end);
                    prev.score = prev.score.min(x.score);
                    prev.support = prev.support.min(x.support);
                    prev.cycles = prev.cycles.max(x.cycles);
                } else {
                    merged.push(x);
                }
            }
            shot.extend(merged);
        }
        all.extend(keep_best(shot));
    }
    all
}

/// Posterisation à plusieurs phases basses (script 11.7, `ValidateMultiPhase`), sur les mêmes
/// paires de 256 px que la décision : chaque phase basse passe déjà les trois limites de base ; la
/// phase de mouvement dépasse leurs maxima global (× 1,10) et local (pire case > 1,50 et × 2).
/// Au moins 6 cycles complets consécutifs, période de 3 à 2 × FPS, dans un plan. Secteurs sans
/// chevauchement (les plus longs d'abord) ; leurs phases basses incertaines deviennent des
/// répétitions.
pub fn validate_multiphase(m: &mut [Pair], shots: &[(i64, i64)], fps: i64) -> Vec<PhaseSector> {
    let mut all = Vec::new();
    for &(s, e) in shots {
        let (lo, hi) = (s as usize, (e as usize).min(m.len()));
        if hi <= lo {
            continue;
        }
        let n = hi - lo;
        let max_period = (2 * fps.max(0) as usize).min(n / 6);
        // lengths[i] : candidates consécutives à partir de la paire lo + i.
        let mut lengths = vec![0usize; n];
        for i in (0..n).rev() {
            if m[lo + i].candidate {
                lengths[i] = 1 + if i + 1 < n { lengths[i + 1] } else { 0 };
            }
        }
        let mut found: Vec<PhaseSector> = Vec::new();
        for p in 3..=max_period {
            let mut good = vec![false; n];
            for i in 0..=n - p {
                let peak = m[lo + i];
                if peak.cut || peak.local <= 1.50 || lengths[i + 1] < p - 1 {
                    continue;
                }
                let (mut mg, mut ml) = (0.0f64, 0.0f64);
                for j in 1..p {
                    mg = mg.max(m[lo + i + j].mad);
                    ml = ml.max(m[lo + i + j].local);
                }
                good[i] = peak.mad >= 1.10 * mg && peak.local >= 2.0 * ml;
            }
            for ph in 0..p {
                let mut j = ph;
                while j < n {
                    if !good[j] {
                        j += p;
                        continue;
                    }
                    let first = j;
                    while j < n && good[j] {
                        j += p;
                    }
                    let count = (j - first) / p;
                    if count < 6 {
                        continue;
                    }
                    let last = first + count * p - 1;
                    let highs: Vec<f64> = (first..=last).step_by(p).map(|k| m[lo + k].mad).collect();
                    let lows: Vec<f64> = (first..=last).step_by(p).map(|k| (1..p).map(|u| m[lo + k + u].mad).fold(0.0, f64::max)).collect();
                    let start = (lo + first) as i64;
                    found.push(PhaseSector {
                        start,
                        end: (lo + last + 1) as i64,
                        period: p as i64,
                        phase: (start + 1) % p as i64,
                        cycles: count as i64,
                        score: 1.0,
                        support: 1.0,
                        high: median(&highs),
                        low: median(&lows),
                        kind: PhaseKind::Poster,
                    });
                }
            }
        }
        found.sort_by(|x, y| (y.end - y.start).cmp(&(x.end - x.start)).then(x.period.cmp(&y.period)).then(x.start.cmp(&y.start)));
        let mut keep: Vec<PhaseSector> = Vec::new();
        for sector in found {
            if keep.iter().any(|o| sector.start < o.end && o.start < sector.end) {
                continue;
            }
            for f in sector.start + 1..=sector.end {
                if f % sector.period == sector.phase {
                    continue;
                }
                let low = &mut m[(f - 1) as usize];
                assert!(low.candidate && !low.cut, "multiphase ledger invariant");
                if low.status == Status::Uncertain {
                    low.status = Status::RepeatPeriodic;
                }
            }
            keep.push(sector);
        }
        all.extend(keep);
    }
    all.sort_by_key(|x| x.start);
    all
}

// ---------------------------------------------------------------------------------------------
// Blocs (11.4)
// ---------------------------------------------------------------------------------------------

/// Blocs cohérents d'au moins 4 paires : acceptés s'ils se détachent des deux côtés (écart global
/// et pire case), ou si un motif de posterisation reconnu disparaît jusqu'à une vraie coupe.
pub fn validate_blocks(m: &mut [Pair], shots: &[(i64, i64)], phases: &[PhaseSector]) {
    let mut peak_phase = vec![false; m.len()];
    for p in phases.iter().filter(|p| p.is_poster() && p.period >= 2) {
        for f in p.start + 1..=p.end {
            let i = f - 1;
            if i >= 0 && (i as usize) < m.len() && f % p.period == p.phase {
                peak_phase[i as usize] = true;
            }
        }
    }
    for &(s, e) in shots {
        let (lo, hi) = (s as usize, (e as usize).min(m.len()));
        let mut a = lo;
        while a < hi {
            if !m[a].block_base() {
                a += 1;
                continue;
            }
            let mut b = a + 1;
            while b < hi && m[b].block_base() {
                b += 1;
            }
            if b - a < 4 || m[a..b].iter().all(|p| p.status.is_repeat()) {
                a = b;
                continue;
            }
            let mg = m[a..b].iter().map(|p| p.mad).fold(0.0, f64::max);
            let ml = m[a..b].iter().map(|p| p.local).fold(0.0, f64::max);
            let (gl, ll): (Vec<f64>, Vec<f64>) = (a.saturating_sub(12).max(lo)..a).map(|j| (m[j].mad, m[j].local)).unzip();
            let (gr, lr): (Vec<f64>, Vec<f64>) = (b..hi.min(b + 12)).map(|j| (m[j].mad, m[j].local)).unzip();
            let (x, y, u, v) = (median(&gl), median(&gr), median(&ll), median(&lr));
            let mut ok = gl.len() >= 2 && gr.len() >= 2 && x.min(y) >= 0.10 && u.min(v) > 0.0 && mg <= 0.20 * x.max(y) && mg <= 0.80 * x.min(y) && ml <= 0.10 * u.min(v);
            // Un mouvement de posterisation reconnu disparaît jusqu'à une VRAIE coupe : la coupe
            // borne le bloc, son grand écart ne sert jamais de référence.
            if !ok && b == hi && hi < m.len() && m[hi].cut && a > lo && peak_phase[a - 1] {
                let (pg, pl): (Vec<f64>, Vec<f64>) = (a.saturating_sub(24).max(lo)..a).filter(|&j| peak_phase[j]).map(|j| (m[j].mad, m[j].local)).unzip();
                if pg.len() >= 3 {
                    let (gx, lx) = (median(&pg), median(&pl));
                    ok = gx > 0.0 && lx > 0.0 && mg <= 0.35 * gx && ml <= 0.10 * lx;
                }
            }
            if ok {
                for p in &mut m[a..b] {
                    if !p.status.is_repeat() {
                        p.status = Status::RepeatBlock;
                    }
                }
            }
            a = b;
        }
    }
}

/// Décision complète sur des mesures déjà faites (script 11.11) : décision de base,
/// posterisation à plusieurs phases, pics de mouvement, blocs. Utilisée par l'analyse et pour
/// rejouer les mesures de Manuel (validation hors film).
pub fn classify(pairs: &mut [Pair], legacy: &[f64], shots: &[(i64, i64)], fps: i64) -> Vec<PhaseSector> {
    decide(pairs, shots, fps);
    let mut phases = validate_multiphase(pairs, shots, fps);
    let poster = phases.clone();
    phases.extend(scan_drops(legacy, shots, fps));
    validate_blocks(pairs, shots, &poster);
    phases
}

// ---------------------------------------------------------------------------------------------
// Marqueurs (script 11.11 : `Build-Events-PerShot`, `Get-Review118`, classes `Review118` et
// `Fade1111`). Présentation seulement : aucune décision de paire n'y change.
// ---------------------------------------------------------------------------------------------

/// Cadence en fraction exacte (24000/1001 pour 23,976).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rate {
    pub num: i64,
    pub den: i64,
}

impl Rate {
    /// Cadence d'un fichier : 23,976, 29,97 et 59,94 en fraction exacte, les autres arrondies à
    /// l'entier (le script n'accepte que ces cadences).
    pub fn of(fps: f64) -> Rate {
        for (n, d) in [(24000, 1001), (30000, 1001), (60000, 1001)] {
            if (fps - n as f64 / d as f64).abs() < 1e-3 {
                return Rate { num: n, den: d };
            }
        }
        Rate { num: fps.round().max(1.0) as i64, den: 1 }
    }

    pub fn actual(self) -> f64 {
        self.num as f64 / self.den as f64
    }
}

/// Repère final, comme une ligne du fichier `_markers.txt` du script : `end` exclusif, genre du
/// script (`hold`, `repeat`, `cadence`, `complex`, `poster`, `drop`, `black`, `white`, `solid`),
/// texte du script (première ligne = libellé).
#[derive(Clone, Debug, PartialEq)]
pub struct FinalMarker {
    pub start: i64,
    pub end: i64,
    pub kind: &'static str,
    pub detail: String,
    /// Suites de copies observées (première, dernière image) regroupées dans ce repère.
    pub runs: Vec<(i64, i64)>,
}

/// Repère de travail.
#[derive(Clone, Debug)]
struct Mk {
    start: i64,
    /// Exclusif.
    end: i64,
    kind: &'static str,
    detail: String,
    /// Suite de copies d'un événement individuel : (première, dernière image, plan).
    run: Option<(i64, i64, usize)>,
    /// Paire isolée : médiane des voisines, nombre de voisines, rapport à la médiane.
    rel: Option<(f64, usize, f64)>,
    runs: Vec<(i64, i64)>,
}

impl Mk {
    fn new(start: i64, last: i64, kind: &'static str, detail: String) -> Mk {
        Mk { start, end: last + 1, kind, detail, run: None, rel: None, runs: Vec::new() }
    }
}

/// Nombre écrit comme `ToString("0.###")` de .NET Framework : 15 chiffres significatifs, puis
/// arrondi au millième (moitié vers l'extérieur), zéros inutiles retirés.
pub fn num3(x: f64) -> String {
    let x: f64 = format!("{x:.14e}").parse().unwrap_or(x);
    let r = (x * 1000.0).round() / 1000.0;
    let s = format!("{r:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// `Math.Round(x, 3)` de .NET (au pair le plus proche).
fn round3_even(x: f64) -> f64 {
    let v = x * 1000.0;
    let r = v.round();
    let r = if (v - v.trunc()).abs() == 0.5 { 2.0 * (v / 2.0).round() } else { r };
    r / 1000.0
}

// --- Fondus au noir (classe `Fade1111`) ------------------------------------------------------

/// Pente d'un fondu, lue depuis le noir vers l'extérieur sur au plus `window` images : montée
/// d'au moins `min_rise`, au moins 2 pas montants (≥ 0,5), 60 % des pas nets montants, premier
/// pas ≤ 55 % et plus grand pas ≤ 65 % de la montée, recul cumulé ≤ 15 %, aucun recul > 2 ni
/// retour sous le départ moins 1.
fn fade_flank(luma: &[f64], edge: usize, step: isize, window: usize, min_rise: f64) -> bool {
    let baseline = luma[edge];
    if !baseline.is_finite() {
        return false;
    }
    let (mut previous, mut first, mut max_up, mut down) = (baseline, 0.0f64, 0.0f64, 0.0f64);
    let (mut positive, mut negative) = (0usize, 0usize);
    for k in 1..=window {
        let i = edge as isize + step * k as isize;
        if i < 0 || i >= luma.len() as isize {
            return false;
        }
        let current = luma[i as usize];
        if !current.is_finite() {
            return false;
        }
        let d = current - previous;
        if k == 1 {
            first = d;
        }
        if d >= 0.5 {
            positive += 1;
        }
        if d <= -0.5 {
            negative += 1;
        }
        max_up = max_up.max(d);
        if d < 0.0 {
            down -= d;
        }
        if d < -2.0 || current < baseline - 1.0 {
            return false;
        }
        let rise = current - baseline;
        if rise >= min_rise && k >= 2 && positive >= 2 && positive * 10 >= 6 * (positive + negative) && first <= 0.55 * rise && max_up <= 0.65 * rise && down <= 0.15 * rise {
            return true;
        }
        previous = current;
    }
    false
}

/// Noirs stricts de moins de `minimum` images entre deux fondus (`ShortBlack`) : pour chaque
/// image, le début de son intervalle noir s'il est retenu.
fn short_black(strict: &[bool], luma: &[f64], minimum: usize) -> Vec<Option<usize>> {
    let n = strict.len();
    let mut notes = vec![None; n];
    if luma.len() != n || minimum < 4 {
        return notes;
    }
    let mut i = 0;
    while i < n {
        if !strict[i] {
            i += 1;
            continue;
        }
        let a = i;
        while i < n && strict[i] {
            i += 1;
        }
        if i - a >= minimum || a == 0 || i == n {
            continue;
        }
        if !fade_flank(luma, a, -1, 2 * minimum, 8.0) || !fade_flank(luma, i - 1, 1, 2 * minimum, 8.0) {
            continue;
        }
        for x in &mut notes[a..i] {
            *x = Some(a);
        }
    }
    notes
}

/// Mesures par image pour les fondus : noir strict, moyenne, case la plus claire, maximum,
/// écart type.
struct FadeData<'a> {
    strict: &'a [bool],
    luma: &'a [f64],
    regional: &'a [f64],
    max_y: &'a [i64],
    std: &'a [f64],
}

impl FadeData<'_> {
    fn near_edge(&self, i: usize) -> bool {
        (0.0..=0.1).contains(&self.luma[i]) && (0..=32).contains(&self.max_y[i]) && (0.0..=0.5).contains(&self.std[i]) && (0.0..=2.0).contains(&self.regional[i])
    }

    fn either_flank(&self, edge: usize, step: isize, window: usize) -> bool {
        fade_flank(self.luma, edge, step, window, 8.0) || fade_flank(self.regional, edge, step, window, 24.0)
    }

    /// Fondu de part et d'autre d'un arrêt qui contient un noyau de noir strict (`EventFade`) :
    /// au plus 3 images presque noires à chaque bout, pente globale ou régionale (case 6 × 6)
    /// des deux côtés.
    fn event_fade(&self, source: i64, last: i64, minimum: usize) -> bool {
        let n = self.strict.len() as i64;
        if minimum < 4 || source < 0 || last >= n || last <= source {
            return false;
        }
        let (source, last) = (source as usize, last as usize);
        let mut core = source;
        while core <= last && !self.strict[core] {
            core += 1;
        }
        if core > last {
            return false;
        }
        let (mut a, mut b) = (core, core);
        while a > 0 && self.strict[a - 1] {
            a -= 1;
        }
        while b + 1 < self.strict.len() && self.strict[b + 1] {
            b += 1;
        }
        if a.saturating_sub(source) > 3 || last.saturating_sub(b) > 3 {
            return false;
        }
        if (source..a).chain(b + 1..=last).any(|i| self.strict[i] || !self.near_edge(i)) {
            return false;
        }
        let (a, b) = (a.min(source), b.max(last));
        if a == 0 || b == self.strict.len() - 1 {
            return false;
        }
        self.either_flank(a, -1, 2 * minimum) && self.either_flank(b, 1, 2 * minimum)
    }
}

/// Intervalles de noir strict d'au moins `minimum` images (`SustainedBlack`).
fn sustained_black(strict: &[bool], minimum: usize) -> Vec<bool> {
    let mut mask = vec![false; strict.len()];
    let mut i = 0;
    while i < strict.len() {
        if !strict[i] {
            i += 1;
            continue;
        }
        let a = i;
        while i < strict.len() && strict[i] {
            i += 1;
        }
        if i - a >= minimum {
            mask[a..i].fill(true);
        }
    }
    mask
}

// --- Classement des suites de copies (classe `Review118`) ------------------------------------

const RATES: [(i64, i64); 8] = [(24000, 1001), (24, 1), (25, 1), (30000, 1001), (30, 1), (50, 1), (60000, 1001), (60, 1)];

#[derive(Clone, Debug)]
struct Pattern {
    first: usize,
    last: usize,
    period: i64,
    missing: i64,
    seen: usize,
    kind: &'static str,
    label: &'static str,
    description: String,
    conversion: bool,
}

fn gcd(mut a: i64, mut b: i64) -> i64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a.abs()
}

/// Conversion de cadence compatible : `r` images répétées sur `p` à `tn/td`.
fn conversion(r: i64, p: i64, tn: i64, td: i64) -> Option<String> {
    RATES.iter().find(|&&(sn, sd)| sn * td < tn * sd && (p - r) * tn * sd == p * sn * td).map(|&(sn, sd)| format!("{} -> {} fps", num3(sn as f64 / sd as f64), num3(tn as f64 / td as f64)))
}

#[allow(clippy::too_many_arguments)]
fn describe(i: usize, j: usize, p: i64, r: i64, missing: i64, balanced: bool, tn: i64, td: i64) -> Pattern {
    let mut x = Pattern { first: i, last: j, period: p, missing, seen: j - i + 1, kind: "cadence", label: "", description: String::new(), conversion: false };
    let cycle = format!("Cycle: {p} frames; {r} repeated per cycle");
    match if balanced { conversion(r, p, tn, td) } else { None } {
        Some(cv) => {
            x.conversion = true;
            x.label = "FPS CONVERSION";
            x.description = format!("Compatible with {cv}\n{cycle}");
        }
        None if balanced && p - r == 1 && r >= 2 => {
            x.kind = "poster";
            x.label = "POSTERIZATION";
            x.description = format!("Estimated effective rate: {} fps", num3(tn as f64 / td as f64 / p as f64));
        }
        None if balanced => {
            x.label = "RETIME";
            x.description = format!("Compatible with {}% speed (same-rate source)\n{cycle}", num3(100.0 * (p - r) as f64 / p as f64));
        }
        None => {
            x.label = "REGULAR REPEAT CADENCE";
            x.description = format!("{cycle}\nCause not determined");
        }
    }
    x
}

/// Le motif `a` est-il meilleur que `b` : va plus loin, moins d'occurrences manquantes, une
/// conversion connue, période plus courte.
fn better(a: &Option<Pattern>, b: &Option<Pattern>) -> bool {
    match (a, b) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(a), Some(b)) => {
            if a.last != b.last {
                a.last > b.last
            } else if a.missing != b.missing {
                a.missing < b.missing
            } else if a.conversion != b.conversion {
                a.conversion
            } else {
                a.period < b.period
            }
        }
    }
}

/// Calendrier rationnel de copies isolées (`FitSingleton`) : `r` copies sur `p` images. Une
/// occurrence manquante n'est jamais inventée : elle est comptée.
#[allow(clippy::too_many_arguments)]
fn fit_singleton(a: &[i64], b: &[i64], i: usize, r: i64, p: i64, tn: i64, td: i64) -> Option<Pattern> {
    if r <= 0 || r * 2 > p || a[i] != b[i] {
        return None;
    }
    let g = gcd(r, p);
    let (r, p) = (r / g, p / g);
    let (mut low, mut high) = (0i64, r);
    let (mut prev, mut direct, mut missing) = (0i64, 0i64, 0i64);
    let (mut short_gap, mut long_gap) = (false, false);
    let variable = p % r != 0;
    let mut best = None;
    for j in i + 1..a.len() {
        if a[j] != b[j] {
            break;
        }
        let delta = a[j] - a[i];
        let k = (delta * r + p / 2) / p;
        if k <= prev || k - prev > 3 {
            break;
        }
        low = low.max(delta * r - k * p);
        high = high.min((delta + 1) * r - k * p);
        if low >= high {
            break;
        }
        if k - prev == 1 {
            direct += 1;
            let gap = a[j] - a[j - 1];
            if gap == p / r {
                short_gap = true;
            }
            if gap == (p + r - 1) / r {
                long_gap = true;
            }
        }
        missing += k - prev - 1;
        prev = k;
        let observed = (j - i + 1) as i64;
        if observed >= 3 && direct >= 2 && observed * 3 >= (k + 1) * 2 && (!variable || (observed >= 5 && direct >= 4 && short_gap && long_gap)) {
            best = Some(describe(i, j, p, r, missing, true, tn, td));
        }
    }
    best
}

/// Le cycle binaire de copies est-il compatible avec un échantillonnage à cadence constante
/// (`Balanced`) ?
fn balanced(a: &[i64], b: &[i64], i: usize, k: usize, p: i64, r: i64) -> bool {
    let (mut lo, mut hi) = (0i64, p);
    let (mut run, mut cum) = (0usize, 0i64);
    for t in 0..p {
        while run < k && a[i + run] - a[i] <= t && b[i + run] - a[i] < t {
            run += 1;
        }
        if run < k && a[i + run] - a[i] <= t && b[i + run] - a[i] >= t {
            cum += 1;
        }
        lo = lo.max(cum * p - (t + 1) * r);
        hi = hi.min((cum + 1) * p - (t + 1) * r);
        if lo >= hi {
            return false;
        }
    }
    cum == r
}

fn best_pattern(a: &[i64], b: &[i64], i: usize, tn: i64, td: i64) -> Option<Pattern> {
    if i + 2 >= a.len() {
        return None;
    }
    let mut best = None;
    if a[i] == b[i] {
        let mut tried = Vec::new();
        let gap = a[i + 1] - a[i];
        for d in 1..=3 {
            if gap % d == 0 && gap / d >= 2 && gap / d <= 100 && !tried.contains(&(gap / d)) {
                tried.push(gap / d);
                let x = fit_singleton(a, b, i, 1, gap / d, tn, td);
                if better(&x, &best) {
                    best = x;
                }
            }
        }
        for &(sn, sd) in &RATES {
            let p0 = tn * sd;
            let r0 = p0 - sn * td;
            if r0 <= 0 || 2 * r0 > p0 || p0 > i32::MAX as i64 {
                continue;
            }
            let g = gcd(p0, r0);
            let x = fit_singleton(a, b, i, r0 / g, p0 / g, tn, td);
            if better(&x, &best) {
                best = x;
            }
        }
    }
    // Cycles composés exacts (suites de longueurs variables) : deux cycles complets plus la
    // première suite du suivant.
    let mut k = 1;
    while k <= 12 && i + 2 * k < a.len() {
        let p = a[i + k] - a[i];
        let r: i64 = (0..k).map(|u| b[i + u] - a[i + u] + 1).sum();
        if (2..=100).contains(&p) && r > 0 && r < p && b[i + k - 1] < a[i] + p {
            let mut j = i + k;
            while j < a.len() {
                let (q, u) = ((j - i) / k, (j - i) % k);
                if a[j] - a[i] != q as i64 * p + a[i + u] - a[i] || b[j] - a[j] != b[i + u] - a[i + u] {
                    break;
                }
                j += 1;
            }
            if j > i + 2 * k {
                let mut x = describe(i, j - 1, p, r, 0, balanced(a, b, i, k, p, r), tn, td);
                if x.kind != "poster" && k > 1 {
                    let gaps: Vec<String> = (0..k).map(|u| (a[i + u + 1] - a[i + u]).to_string()).collect();
                    let lens: Vec<String> = (0..k).map(|u| (b[i + u] - a[i + u] + 1).to_string()).collect();
                    x.description += &format!("\nCyclic intervals: {} frames", gaps.join(", "));
                    if r != k as i64 {
                        x.description += &format!("\nRepeated frames per run: {}", lens.join(", "));
                    }
                }
                let x = Some(x);
                if better(&x, &best) {
                    best = x;
                }
            }
        }
        k += 1;
    }
    best
}

/// Classe les suites de copies d'un plan (`Group`) : `a` et `b`, première et dernière copie de
/// chaque suite, dans l'ordre.
fn group_runs(a: &[i64], b: &[i64], tn: i64, td: i64) -> Vec<Pattern> {
    let near = (tn as f64 / td as f64).ceil() as i64;
    let mut result = Vec::new();
    let mut i = 0;
    let single = |first: usize, last: usize, kind, label| Pattern { first, last, period: 0, missing: 0, seen: last - first + 1, kind, label, description: String::new(), conversion: false };
    while i < a.len() {
        if let Some(x) = best_pattern(a, b, i, tn, td) {
            i = x.last + 1;
            result.push(x);
            continue;
        }
        // De courtes suites non résolues peuvent partager un repère, sans jamais avaler un arrêt
        // plus long ni le début d'une cadence reconnue.
        let run_len = |j: usize| b[j] - a[j] + 1;
        let mut j = i;
        if run_len(i) <= 3 {
            while j + 1 < a.len() && run_len(j + 1) <= 3 && a[j + 1] - b[j] <= near && best_pattern(a, b, j + 1, tn, td).is_none() {
                j += 1;
            }
        }
        if j - i >= 2 {
            let mut x = single(i, j, "complex", "IRREGULAR CADENCE");
            x.description = "Repeat pattern not resolved".into();
            result.push(x);
            i = j + 1;
            continue;
        }
        let one = b[i] == a[i];
        result.push(single(i, i, if one { "repeat" } else { "hold" }, if one { "REPEATED FRAME" } else { "FRAME HOLD" }));
        i += 1;
    }
    result
}

// --- Repères (`Get-Temporal89Markers -Presentation118`, `Get-Review118`) ---------------------

/// Deux copies isolées nettes à une seconde d'écart dans un plan court, sans place pour une
/// troisième (`Get-Review89Base`) : cadence probable.
fn near_second_pair(x: &Mk, y: &Mk, shot: (i64, i64), fps: i64) -> bool {
    let period = y.start - x.start;
    let strong = |m: &Mk| m.rel.is_some_and(|(med, cnt, ratio)| cnt >= 4 && med >= 0.06 && ratio <= 0.15);
    x.kind == "repeat" && y.kind == "repeat" && x.end - x.start == 1 && y.end - y.start == 1 && [24, 25, 30].contains(&fps) && (period - fps).abs() <= 1 && x.start - period <= shot.0 && y.start + period > shot.1 && strong(x) && strong(y)
}

/// Secteurs de posterisation (avec les copies qu'ils expliquent) et pics de mouvement, puis les
/// repères restants.
fn phase_markers(original: Vec<Mk>, posters: &[PhaseSector], drops: &[PhaseSector], shots: &[(i64, i64)], fps: i64, real_fps: f64) -> Vec<Mk> {
    struct G {
        shot: usize,
        period: i64,
        phase: i64,
        start: i64,
        end: i64,
        spans: Vec<PhaseSector>,
    }
    let mut groups: Vec<G> = Vec::new();
    let mut sorted: Vec<PhaseSector> = posters.to_vec();
    sorted.sort_by_key(|p| (p.start, p.end));
    let mut si = 0;
    for p in sorted {
        while si < shots.len() && shots[si].1 < p.start {
            si += 1;
        }
        if si >= shots.len() {
            break;
        }
        match groups.last_mut() {
            Some(g) if g.shot == si && g.period == p.period && p.start - g.end - 1 <= fps && g.phase == p.phase => {
                g.end = p.end;
                g.spans.push(p);
            }
            _ => groups.push(G { shot: si, period: p.period, phase: p.phase, start: p.start, end: p.end, spans: vec![p] }),
        }
    }
    let mut used = vec![false; original.len()];
    let mut result = Vec::new();
    for g in &groups {
        let shot = shots[g.shot];
        let in_repeat_phase = |f: i64| g.spans.iter().any(|p| f > p.start && f <= p.end && f % p.period != p.phase);
        let mut runs = Vec::new();
        for (i, m) in original.iter().enumerate() {
            if used[i] || !matches!(m.kind, "hold" | "repeat") || m.start < shot.0 || m.end - 1 > shot.1 {
                continue;
            }
            let (a, b) = m.run.map(|r| (r.0, r.1)).unwrap_or((m.start, m.end - 1));
            if (a..=b).all(in_repeat_phase) {
                used[i] = true;
                runs.push((a, b));
            }
        }
        let rate = round3_even(real_fps / g.period as f64);
        let mut mk = Mk::new(g.start, g.end, "poster", format!("POSTERIZATION\nEstimated effective rate: {} fps", num3(rate)));
        mk.runs = runs;
        result.push(mk);
    }
    for p in drops {
        let mut detail = format!("POSSIBLE DROPPED-FRAME CADENCE\nPeriod: {} frames", p.period);
        let integer = (real_fps - 24.0).abs() < 1e-6;
        if fps == 24 && p.period == 4 {
            detail += if integer { "\nCompatible with 30 -> 24 fps" } else { "\nCompatible with 29.97 -> 23.976 fps" };
        } else if fps == 24 && p.period == 24 && integer {
            detail += "\nCompatible with 25 -> 24 fps";
        } else if fps == 25 && p.period == 5 {
            detail += "\nCompatible with 30 -> 25 fps";
        }
        detail += "\nMotion-peak evidence; review visually.";
        result.push(Mk::new(p.start, p.end, "drop", detail));
    }
    result.extend(original.into_iter().zip(used).filter(|(_, u)| !u).map(|(m, _)| m));
    result
}

/// Repères d'un tronçon de plan (`Add-Review118Segment`).
#[allow(clippy::too_many_arguments)]
fn add_segment(items: &[Mk], out: &mut Vec<Mk>, shot: (i64, i64), fps: i64, rate: Rate, whole_shot: bool, tc: &dyn Fn(i64) -> String) {
    if items.is_empty() {
        return;
    }
    let a: Vec<i64> = items.iter().map(|m| m.start).collect();
    let b: Vec<i64> = items.iter().map(|m| m.end - 1).collect();
    if whole_shot && items.len() == 2 && near_second_pair(&items[0], &items[1], shot, fps) {
        let mut mk = Mk::new(a[0], b[1], "cadence", format!("POSSIBLE REPEAT CADENCE\nObserved separation: {} frames\nOccurrences: 2\nObserved TCs: {}, {}", a[1] - a[0], tc(a[0]), tc(a[1])));
        mk.runs = vec![(a[0], b[0]), (a[1], b[1])];
        out.push(mk);
        return;
    }
    for g in group_runs(&a, &b, rate.num, rate.den) {
        let (start, end) = (a[g.first], b[g.last]);
        let mut detail = g.label.to_string();
        match g.kind {
            "repeat" => detail += &format!("\nTC: {}", tc(start)),
            "hold" => {
                let extra = end - start + 1;
                detail += &format!("\nIN: {}\nOUT: {}\nExtra repeated frames: {extra}\nHold duration including source: {} s", tc(start), tc(end), num3((extra + 1) as f64 / rate.actual()));
            }
            "poster" => detail += &format!("\n{}", g.description),
            _ => {
                detail += &format!("\n{}\nObserved repeat runs: {}", g.description, g.seen);
                if g.missing > 0 {
                    detail += &format!("\nUnobserved expected occurrences: {}", g.missing);
                }
                let gaps: Vec<i64> = (g.first + 1..=g.last).map(|j| a[j] - a[j - 1]).collect();
                if !gaps.is_empty() {
                    let dist = |v: &[i64]| {
                        let mut u: Vec<i64> = v.to_vec();
                        u.sort();
                        u.dedup();
                        u.iter().map(|x| format!("{x}f x{}", v.iter().filter(|y| *y == x).count())).collect::<Vec<_>>().join(", ")
                    };
                    if g.kind == "complex" {
                        let lens: Vec<i64> = (g.first..=g.last).map(|j| b[j] - a[j] + 1).collect();
                        detail += &format!("\nIntervals: {}\nRepeat lengths: {}", dist(&gaps), dist(&lens));
                    } else {
                        let mut u = gaps.clone();
                        u.sort();
                        u.dedup();
                        detail += &format!("\nObserved intervals: {} frames", u.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", "));
                    }
                }
            }
        }
        let mut mk = Mk::new(start, end, g.kind, detail);
        if g.last > g.first {
            mk.runs = (g.first..=g.last).map(|j| (a[j], b[j])).collect();
        }
        out.push(mk);
    }
}

/// Repères finaux du script 11.11 à partir des décisions de paires, des secteurs périodiques et
/// des mesures d'uniformité. `fps` : base entière du TC ; `rate` : cadence exacte ; `tc` : écrit
/// le TC d'une image.
#[allow(clippy::too_many_arguments)]
pub fn final_markers(m: &[Pair], uni: &[Uniform], shots: &[(i64, i64)], phases: &[PhaseSector], fps: i64, rate: Rate, tc: &dyn Fn(i64) -> String) -> Vec<FinalMarker> {
    let actual = rate.actual();
    // Événements individuels : suites de copies consécutives dans un plan (A-B-B-C : le second B).
    let mut individual = Vec::new();
    for (k, &(s, e)) in shots.iter().enumerate() {
        let mut f = s + 1;
        while f <= e {
            if !m[(f - 1) as usize].status.is_repeat() {
                f += 1;
                continue;
            }
            let r0 = f;
            while f <= e && m[(f - 1) as usize].status.is_repeat() {
                f += 1;
            }
            let extra = f - r0;
            let mut mk = Mk::new(r0, f - 1, if extra >= 2 { "hold" } else { "repeat" }, String::new());
            mk.run = Some((r0, f - 1, k));
            if extra == 1 {
                let p = &m[(r0 - 1) as usize];
                mk.rel = Some((p.context_median, p.context_count, if p.context_median > 0.0 { p.mad / p.context_median } else { f64::NAN }));
            }
            individual.push(mk);
        }
    }
    // Insertions d'images unies.
    let mads: Vec<f64> = m.iter().map(|p| p.mad).collect();
    let spatial: Vec<Mk> = insertions(uni, &mads)
        .0
        .into_iter()
        .map(|x| Mk::new(x.start, x.end, match x.tone { Tone::Black => "black", Tone::White => "white", Tone::Solid => "solid" }, String::new()))
        .collect();
    // Copies dans du noir : noir strict d'au moins une seconde, ou noir entre deux fondus.
    let minimum = actual.ceil() as usize;
    let strict: Vec<bool> = uni.iter().map(|u| u.black).collect();
    let luma: Vec<f64> = uni.iter().map(|u| u.mean).collect();
    let regional: Vec<f64> = uni.iter().map(|u| u.tile_hi).collect();
    let max_y: Vec<i64> = uni.iter().map(|u| u.max as i64).collect();
    let std: Vec<f64> = uni.iter().map(|u| u.sd).collect();
    let fade = FadeData { strict: &strict, luma: &luma, regional: &regional, max_y: &max_y, std: &std };
    let long_black = sustained_black(&strict, minimum);
    let fade_black = short_black(&strict, &luma, minimum);
    let n = strict.len() as i64;
    let mut suppressed: Vec<(i64, i64)> = Vec::new();
    let mut review = Vec::new();
    for mk in individual {
        let (source, last) = (mk.start - 1, mk.end - 1);
        let inside = source >= 0 && last < n;
        let all_black = inside && (source..=last).all(|f| long_black[f as usize]);
        let short_fade = !all_black && inside && fade_black[source as usize].is_some() && (source..=last).all(|f| fade_black[f as usize] == fade_black[source as usize]);
        if all_black || short_fade || fade.event_fade(source, last, minimum) {
            suppressed.push((mk.start, mk.end));
            continue;
        }
        if !spatial.iter().any(|p| p.start < mk.start && p.end >= mk.end) {
            review.push(mk);
        }
    }
    let posters: Vec<PhaseSector> = phases.iter().filter(|p| p.is_poster()).copied().collect();
    let drops: Vec<PhaseSector> = phases.iter().filter(|p| !p.is_poster()).copied().collect();
    let initial = phase_markers(review.into_iter().chain(spatial).collect(), &posters, &drops, shots, fps, actual);
    // Par plan, les copies sont classées par tronçons, sans regrouper à travers un autre repère
    // ni un noir écarté.
    let mut out: Vec<Mk> = Vec::new();
    let mut by_shot: Vec<Vec<Mk>> = vec![Vec::new(); shots.len()];
    let mut barriers: Vec<(i64, i64)> = suppressed;
    for mk in initial {
        match (mk.kind, mk.run) {
            ("hold" | "repeat", Some(r)) => by_shot[r.2].push(mk),
            _ => {
                barriers.push((mk.start, mk.end));
                out.push(mk);
            }
        }
    }
    for (k, mut items) in by_shot.into_iter().enumerate() {
        if items.is_empty() {
            continue;
        }
        let shot = shots[k];
        items.sort_by_key(|x| x.start);
        let local: Vec<(i64, i64)> = barriers.iter().copied().filter(|b| b.0 <= shot.1 && b.1 > shot.0).collect();
        let mut segment: Vec<Mk> = Vec::new();
        for mk in &items {
            if let Some(prev) = segment.last() {
                if local.iter().any(|p| p.0 < mk.end && p.1 > prev.start) {
                    add_segment(&segment, &mut out, shot, fps, rate, false, tc);
                    segment.clear();
                }
            }
            segment.push(mk.clone());
        }
        let whole = segment.len() == items.len() && local.is_empty();
        add_segment(&segment, &mut out, shot, fps, rate, whole, tc);
    }
    for mk in &mut out {
        let label = match mk.kind {
            "black" => "BLACK FRAME INSERTION",
            "white" => "WHITE FRAME INSERTION",
            "solid" => "UNIFORM TONE INSERTION",
            _ => continue,
        };
        mk.detail = format!("{label}\nIN: {}\nOUT: {}\nFrames: {}", tc(mk.start), tc(mk.end - 1), mk.end - mk.start);
    }
    out.sort_by(|x, y| (x.start, x.end, x.kind).cmp(&(y.start, y.end, y.kind)));
    out.into_iter().map(|mk| FinalMarker { start: mk.start, end: mk.end, kind: mk.kind, detail: mk.detail, runs: mk.runs }).collect()
}

pub struct TemporalResult {
    pub events: Vec<Event>,
    /// Plans détectés : (première image, dernière image).
    pub shots: Vec<(i64, i64)>,
    pub shot_count: usize,
    pub median_mad: f64,
}

/// Décision complète et repères d'un analyseur : plans, paires, motifs, blocs, repères.
pub fn markers(a: &TemporalAnalyzer, fps: i64, rate: Rate, tc: &dyn Fn(i64) -> String) -> (Vec<FinalMarker>, Vec<(i64, i64)>, f64) {
    let n = a.frame_count();
    if n < 2 {
        return (Vec::new(), Vec::new(), 0.0);
    }
    let med = median(&a.legacy);
    let shots = build_shots(&a.legacy, n, 20.0f64.max(med * 12.0));
    let mut m = a.pairs.clone();
    let phases = classify(&mut m, &a.legacy, &shots, fps);
    let uni: Vec<Uniform> = a.frames.iter().map(|x| x.uni).collect();
    (final_markers(&m, &uni, &shots, &phases, fps, rate, tc), shots, med)
}

/// Libellé d'un repère pour la liste des défauts (le script écrit en majuscules).
fn label_of(kind: &str, first: &str) -> String {
    match (kind, first) {
        ("hold", _) => "Frame hold".into(),
        ("repeat", _) => "Repeated frame".into(),
        ("complex", _) => "Irregular cadence".into(),
        ("drop", _) => "Possible dropped-frame cadence".into(),
        ("black", _) => "Black frame insertion".into(),
        ("white", _) => "White frame insertion".into(),
        ("solid", _) => "Uniform tone insertion".into(),
        (_, "FPS CONVERSION") => "FPS conversion".into(),
        (_, "RETIME") => "Retime".into(),
        (_, "POSTERIZATION") => "Posterization".into(),
        (_, "REGULAR REPEAT CADENCE") => "Regular repeat cadence".into(),
        (_, "POSSIBLE REPEAT CADENCE") => "Possible repeat cadence".into(),
        (_, other) => other.into(),
    }
}

pub fn analyze(a: &TemporalAnalyzer, base: TcBase, start_tc: i64, rate: Rate) -> TemporalResult {
    let fps = base.fps.max(1) as i64;
    let tc = |f: i64| base.format(start_tc + f);
    let (marks, shots, med) = markers(a, fps, rate, &tc);
    let mut events: Vec<Event> = marks
        .into_iter()
        .map(|mk| {
            let (check, sev, exp) = match mk.kind {
                "repeat" | "complex" => ("temporal.repeat", Severity::Warning, false),
                "hold" => ("temporal.hold", Severity::Warning, false),
                "cadence" | "poster" => ("temporal.cadence", Severity::Warning, false),
                "drop" => ("temporal.dropped_cadence", Severity::Warning, true),
                _ => ("temporal.single_frame", Severity::Warning, false),
            };
            let mut lines = mk.detail.lines();
            let label = label_of(mk.kind, lines.next().unwrap_or(""));
            // Les TC de début et de fin sont déjà ceux du défaut.
            let detail: Vec<&str> = lines.filter(|l| !l.starts_with("IN: ") && !l.starts_with("OUT: ") && !l.starts_with("TC: ")).collect();
            Event {
                start_frame: mk.start,
                end_frame: mk.end - 1,
                tc_in: tc(mk.start),
                tc_out: tc(mk.end - 1),
                experimental: exp,
                occurrences: if mk.runs.len() > 1 { mk.runs } else { Vec::new() },
                ..Event::whole(check, sev, label, detail.join("; "))
            }
        })
        .collect();
    events.sort_by_key(|e| e.start_frame);
    TemporalResult { events, shot_count: shots.len(), shots, median_mad: med }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(mad: f64, local: f64, changed: f64) -> Pair {
        Pair::new(mad, local, changed)
    }

    fn statuses(m: &[Pair]) -> Vec<&'static str> {
        m.iter().map(|p| p.status.name()).collect()
    }

    // Tests repris du script 11.4 (`Stream256.SelfTest`, `TestBlocks`, `Temporal87.SelfTest`).

    #[test]
    fn arret_borne_et_creux_isole() {
        let mut m: Vec<Pair> = (0..32).map(|_| pair(3.0, 10.0, 0.2)).collect();
        for p in &mut m[8..=14] {
            *p = pair(0.5, 0.9, 0.0008);
        }
        m[23] = pair(0.1, 0.6, 0.0001);
        decide(&mut m, &[(0, 32)], 24);
        assert!(m[8..=14].iter().all(|p| p.status == Status::RepeatVisual), "{:?}", statuses(&m));
        assert_eq!(m[23].status, Status::RepeatVisual);
    }

    #[test]
    fn arret_naturel_d_un_cote_n_est_pas_une_repetition() {
        let mut m: Vec<Pair> = (0..24).map(|i| if i < 10 { pair(2.0, 8.0, 0.1) } else { pair(0.30, 0.8, 0.001) }).collect();
        decide(&mut m, &[(0, 24)], 24);
        assert!(!m.iter().any(|p| p.status.is_repeat()));
    }

    #[test]
    fn plan_presque_plat_rien() {
        let mut m: Vec<Pair> = (0..40).map(|_| pair(0.30, 0.8, 0.001)).collect();
        m[8].mad = 0.26;
        m[17].mad = 0.27;
        m[25].mad = 0.25;
        decide(&mut m, &[(0, 40)], 24);
        assert!(!m.iter().any(|p| p.status.is_repeat()));
    }

    #[test]
    fn cadence_faible_huit_cycles_contre_trois() {
        let mut m: Vec<Pair> = (0..44).map(|_| pair(0.50, 1.0, 0.001)).collect();
        for i in (1..=29).step_by(4) {
            m[i].mad = 0.35;
        }
        decide(&mut m, &[(0, 44)], 24);
        assert!((1..=29).step_by(4).all(|i| m[i].status == Status::RepeatPeriodic), "{:?}", statuses(&m));
        let mut m: Vec<Pair> = (0..24).map(|_| pair(0.50, 1.0, 0.001)).collect();
        for i in (1..=9).step_by(4) {
            m[i].mad = 0.35;
        }
        decide(&mut m, &[(0, 24)], 24);
        assert!(!m.iter().any(|p| p.status.is_repeat()));
    }

    #[test]
    fn egalite_au_bord_et_plan_uni() {
        let mut m: Vec<Pair> = (0..20).map(|i| if i < 7 { pair(2.0, 8.0, 0.1) } else { pair(0.0, 0.0, 0.0) }).collect();
        decide(&mut m, &[(0, 11), (12, 20)], 24);
        assert!(m[7..=10].iter().all(|p| p.status == Status::RepeatGrayZero), "{:?}", statuses(&m));
        assert_eq!(m[11].status, Status::Cut);
        assert!(!m[12..].iter().any(|p| p.status.is_repeat()));
    }

    #[test]
    fn bloc_a_sortie_progressive() {
        let mut m: Vec<Pair> = (0..40).map(|i| if i < 12 { pair(12.0, 80.0, 0.03) } else { pair(0.70, 30.0, 0.03) }).collect();
        for (i, p) in m.iter_mut().enumerate().take(19).skip(12) {
            *p = pair(0.52, if i == 18 { 2.19 } else { 0.90 }, 0.001);
        }
        decide(&mut m, &[(0, 40)], 24);
        validate_blocks(&mut m, &[(0, 40)], &[]);
        assert!(m[12..19].iter().all(|p| p.status == Status::RepeatBlock), "{:?}", statuses(&m));
    }

    #[test]
    fn arret_naturel_en_bloc_refuse() {
        let mut m: Vec<Pair> = (0..40).map(|i| if i < 12 { pair(12.0, 80.0, 0.2) } else { pair(0.52, 1.0, 0.001) }).collect();
        decide(&mut m, &[(0, 40)], 24);
        validate_blocks(&mut m, &[(0, 40)], &[]);
        assert!(!m.iter().any(|p| p.status.is_repeat()));
    }

    fn poster_then_block(n: usize) -> Vec<Pair> {
        (0..n).map(|i| if i < 24 && (i + 1) % 3 == 0 { pair(1.5, 30.0, 0.1) } else { pair(0.38, 1.0, 0.001) }).collect()
    }

    #[test]
    fn posterisation_jusqu_a_la_coupe() {
        let mut m = poster_then_block(60);
        m[27].local = 1.6;
        m[54] = pair(75.0, 100.0, 0.9);
        let phases = [PhaseSector { start: 0, end: 26, period: 3, phase: 0, cycles: 9, score: 1.0, support: 1.0, high: 1.5, low: 0.38, kind: PhaseKind::Poster }];
        let shots = [(0, 54), (55, 60)];
        decide(&mut m, &shots, 24);
        validate_blocks(&mut m, &shots, &phases);
        assert!(m[24..54].iter().all(|p| p.status == Status::RepeatBlock), "{:?}", statuses(&m));
        assert_eq!(m[54].status, Status::Cut);
        // La même suite finie par un bord de plage arbitraire (pas une coupe) : rien.
        let mut t = poster_then_block(54);
        decide(&mut t, &[(0, 54)], 24);
        validate_blocks(&mut t, &[(0, 54)], &phases);
        assert!(!t[24..54].iter().any(|p| p.status.is_repeat()));
    }

    /// Autotests du script 11.11 (`TestMultiPhase` et la suite intégrée de `TestBlocks`).
    #[test]
    fn posterisation_multiphase() {
        // Faible contraste global, mouvement régional net une image sur trois.
        let mk = |n: usize, peak_local: f64, low_local: f64, low_changed: f64| -> Vec<Pair> {
            (0..n).map(|i| if i % 3 == 0 { pair(0.51, peak_local, 0.01) } else { pair(0.43, low_local, low_changed) }).collect()
        };
        let mut m = mk(36, 3.0, 0.8, 0.001);
        decide(&mut m, &[(0, 36)], 24);
        let p = validate_multiphase(&mut m, &[(0, 36)], 24);
        assert!(p.len() == 1 && p[0].period == 3 && p[0].start == 0 && p[0].end == 36 && p[0].phase == 1, "{p:?}");
        assert!((0..36).filter(|i| i % 3 != 0).all(|i| m[i].status.is_repeat()), "{:?}", statuses(&m));
        // Même modulation globale, mais du mouvement local partout.
        let mut m = mk(36, 2.0, 2.0, 0.01);
        decide(&mut m, &[(0, 36)], 24);
        assert!(validate_multiphase(&mut m, &[(0, 36)], 24).is_empty());
        // Cinq cycles seulement, plans séparés.
        let mut m = mk(35, 3.0, 0.8, 0.001);
        decide(&mut m, &[(0, 17), (18, 35)], 24);
        assert!(validate_multiphase(&mut m, &[(0, 17), (18, 35)], 24).is_empty());
        // Posterisation jusqu'à une coupe, phases fournies par la validation 256 px.
        let mut m: Vec<Pair> = (0..60).map(|i| if i < 24 && (i + 1) % 3 == 0 { pair(1.5, 30.0, 0.1) } else { pair(0.38, 1.0, 0.001) }).collect();
        m[27] = pair(0.38, 1.6, 0.001);
        m[54] = pair(75.0, 100.0, 0.9);
        let shots = [(0, 54), (55, 60)];
        decide(&mut m, &shots, 24);
        let v = validate_multiphase(&mut m, &shots, 24);
        assert!(v.len() == 1 && v[0].period == 3, "{v:?}");
        validate_blocks(&mut m, &shots, &v);
        assert!(m[24..54].iter().all(|p| p.status.is_repeat()), "{:?}", statuses(&m));
    }

    #[test]
    fn pics_de_mouvement() {
        let n = 96i64;
        let lm: Vec<f64> = (1..n).map(|i| if i % 4 == 0 { 2.0 } else { 1.0 }).collect();
        let d = scan_drops(&lm, &[(0, n - 1)], 24);
        assert!(!d.is_empty() && d[0].period == 4, "{d:?}");
        let lm = vec![0.05; (n - 1) as usize];
        assert!(scan_drops(&lm, &[(0, n - 1)], 24).is_empty());
    }

    /// Autotests du script 11.11 (`Fade1111.SelfTest`).
    #[test]
    fn fondus_au_noir() {
        let mut y = vec![40.0; 60];
        let mut b = vec![false; 60];
        for i in 20..32 {
            y[i] = 0.0;
            b[i] = true;
        }
        for k in 1..=4 {
            y[20 - k] = 4.0 * k as f64;
            y[31 + k] = 4.0 * k as f64;
        }
        let n = short_black(&b, &y, 25);
        assert!(n[20].is_some() && n[31].is_some() && n[19].is_none() && n[32].is_none(), "fondu des deux côtés");
        let old = y[32];
        y[32] = 40.0;
        assert!(short_black(&b, &y, 25)[20].is_none(), "sortie franche");
        y[32] = old;
        let old = y[19];
        y[19] = 40.0;
        assert!(short_black(&b, &y, 25)[20].is_none(), "entrée franche");
        y[19] = old;
        y[33] = 1.0;
        assert!(short_black(&b, &y, 25)[20].is_none(), "retour");
        y[33] = 8.0;
        for k in 1..=4 {
            y[31 + k] = 1.5 * k as f64;
        }
        y[36..].fill(6.0);
        assert!(short_black(&b, &y, 25)[20].is_none(), "montée insuffisante");
        y[36..].fill(40.0);
        for k in 1..=4 {
            y[31 + k] = 4.0 * k as f64;
        }
        assert!(short_black(&b, &y, 12)[20].is_none(), "noir long : règle séparée");
        let mut edge = vec![false; 60];
        edge[..10].fill(true);
        assert!(short_black(&edge, &y, 25)[0].is_none(), "bord de plage");
        assert!(short_black(&b, &[], 25)[20].is_none(), "sans luminance");
        y[32] = 1.0;
        y[33] = 2.0;
        y[34] = 3.0;
        y[35] = 40.0;
        assert!(short_black(&b, &y, 25)[20].is_none(), "palier sombre puis coupe");
        let curve = [1.0, 2.0, 4.0, 7.0, 10.0, 9.5, 13.0, 17.0];
        for k in 1..=curve.len() {
            y[20 - k] = curve[k - 1];
            y[31 + k] = curve[k - 1];
        }
        assert!(short_black(&b, &y, 25)[20].is_some(), "fondu courbe");
        for i in 0..60 {
            if !b[i] {
                y[i] = 8.0;
            }
        }
        y[19] = 4.0;
        y[32] = 4.0;
        assert!(short_black(&b, &y, 25)[20].is_some(), "fondu court vers une scène sombre");
        let stepped = [0.2, 0.2, 2.2, 2.3, 20.3, 20.3, 34.0];
        for i in 0..60 {
            if !b[i] {
                y[i] = 34.0;
            }
        }
        for k in 1..=stepped.len() {
            y[20 - k] = stepped[k - 1];
            y[31 + k] = stepped[k - 1];
        }
        assert!(short_black(&b, &y, 25)[20].is_some(), "fondu par paliers");
        y[32..].fill(40.0);
        assert!(short_black(&b, &y, 25)[20].is_none(), "coupe franche");
        let mut slow = vec![0.0; 120];
        let mut sb = vec![false; 120];
        sb[50..60].fill(true);
        for k in 1..=50 {
            let v = (k as f64 / 3.0).floor() * 0.75;
            slow[50 - k] = v;
            slow[59 + k] = v;
        }
        assert!(short_black(&sb, &slow, 25)[50].is_some(), "fenêtre de deux secondes");
        // Petit titre sur noir : preuves globale et régionale mêlées.
        let (mut yy, mut rr, mut mm, mut ss, mut bb) = (vec![40.0; 100], vec![80.0; 100], vec![100i64; 100], vec![10.0; 100], vec![false; 100]);
        for j in 30..=45 {
            bb[j] = true;
            yy[j] = 0.0;
            rr[j] = 0.0;
            ss[j] = 0.0;
            mm[j] = 0;
        }
        for k in 1..=8 {
            yy[30 - k] = 4.0 * k as f64;
            rr[30 - k] = 8.0 * k as f64;
            yy[45 + k] = 0.1 * k as f64;
            rr[45 + k] = 6.0 * k as f64;
        }
        assert!(short_black(&bb, &yy, 25)[30].is_none(), "titre : pas un fondu global");
        let ev = |bb: &[bool], yy: &[f64], rr: &[f64], mm: &[i64], ss: &[f64], s: i64, l: i64| FadeData { strict: bb, luma: yy, regional: rr, max_y: mm, std: ss }.event_fade(s, l, 25);
        assert!(ev(&bb, &yy, &rr, &mm, &ss, 30, 45), "fondu global et régional");
        rr[46] = 80.0;
        assert!(!ev(&bb, &yy, &rr, &mm, &ss, 30, 45), "bord régional franc gardé");
        rr[46] = 6.0;
        for j in 30..=58 {
            bb[j] = true;
            yy[j] = 0.0;
            rr[j] = 0.0;
            ss[j] = 0.0;
            mm[j] = 0;
        }
        bb[59] = false;
        yy[59] = 0.002;
        rr[59] = 1.4;
        mm[59] = 18;
        ss[59] = 0.14;
        for k in 1..=8 {
            yy[59 + k] = k as f64;
            rr[59 + k] = 4.0 * k as f64;
        }
        assert!(ev(&bb, &yy, &rr, &mm, &ss, 30, 59), "noir long, bout presque noir");
        mm[59] = 40;
        assert!(!ev(&bb, &yy, &rr, &mm, &ss, 30, 59), "bout clair gardé");
        mm[59] = 18;
        yy[60] = 40.0;
        rr[60] = 80.0;
        assert!(!ev(&bb, &yy, &rr, &mm, &ss, 30, 59), "presque noir puis sortie franche");
        assert!(!ev(&bb, &yy, &rr, &mm, &ss, 0, 1), "sans noyau noir");
    }

    /// Autotests du script 11.11 (`Review118.SelfTest`).
    #[test]
    fn classement_des_cadences() {
        for speed in [50, 60, 70, 75, 80, 90] {
            let (mut a, mut b, mut s) = (Vec::new(), Vec::new(), -1i64);
            for f in 1..=120i64 {
                let rep = f * speed / 100 == (f - 1) * speed / 100;
                if rep && s < 0 {
                    s = f;
                }
                if !rep && s >= 0 {
                    a.push(s);
                    b.push(f - 1);
                    s = -1;
                }
            }
            if s >= 0 {
                a.push(s);
                b.push(120);
            }
            let g = group_runs(&a, &b, 25, 1);
            assert!(g[0].label == "RETIME" && g[0].description.contains(&format!("{speed}% speed")), "retime {speed} {g:?}");
        }
        let x = group_runs(&[25, 50, 75, 125, 150, 175], &[25, 50, 75, 125, 150, 175], 25, 1);
        assert!(x.len() == 1 && x[0].conversion && x[0].period == 25 && x[0].missing == 1, "{x:?}");
        let x = group_runs(&[10, 35, 60, 92, 117, 142], &[10, 35, 60, 92, 117, 142], 25, 1);
        assert!(x.len() == 2 && x[0].last == 2 && x[1].first == 3, "changement de phase {x:?}");
        let af: Vec<i64> = (0..12).map(|k| k * 1001 / 41 + 100).collect();
        let x = group_runs(&af, &af, 25, 1);
        assert!(x[0].conversion && x[0].period == 1001 && x[0].description.contains("41 repeated"), "23.976 -> 25 {x:?}");
        let x = group_runs(&[5, 10, 15, 20, 25], &[5, 10, 15, 20, 25], 30000, 1001);
        assert!(x[0].conversion && x[0].period == 5 && x[0].description.contains("23.976 -> 29.97 fps"), "{x:?}");
        let x = group_runs(&[4, 7, 10, 13, 16], &[5, 8, 11, 14, 17], 24, 1);
        assert!(x[0].kind == "poster" && x[0].period == 3, "{x:?}");
        let mut strict = vec![false; 53];
        strict[..24].fill(true);
        strict[25..50].fill(true);
        let q = sustained_black(&strict, 25);
        assert!(!q[0] && !q[24] && q[25] && q[49] && !q[50]);
        let x = group_runs(&[10, 12, 15], &[10, 12, 15], 25, 1);
        assert!(x.len() == 1 && x[0].label == "IRREGULAR CADENCE", "{x:?}");
    }

    fn tc25(f: i64) -> String {
        TcBase { fps: 25, drop: false }.format(f)
    }

    /// Paires (avec contexte) dont les destinations `holds` sont des répétitions, dans un seul plan
    /// de 0 à `n` - 1.
    fn ledger_with(n: usize, holds: &[std::ops::RangeInclusive<usize>]) -> Vec<Pair> {
        let mut m: Vec<Pair> = (0..n - 1).map(|_| pair(2.0, 4.0, 0.3)).collect();
        for r in holds {
            for f in r.clone() {
                m[f - 1].status = Status::RepeatVisual;
                m[f - 1].context_median = 0.5;
                m[f - 1].context_count = 12;
                m[f - 1].mad = 0.01;
            }
        }
        m
    }

    /// Autotests du script 11.11 (`Test-Review118Presentation`), avec un décalage nul.
    #[test]
    fn presentation_noir_et_fondus() {
        let shot = [(0i64, 79i64)];
        let m = ledger_with(80, &[1..=24, 31..=54]);
        let mut uni = vec![Uniform { mean: 40.0, max: 100, sd: 10.0, tile_hi: 80.0, ..Uniform::default() }; 80];
        let black = Uniform { mean: 0.0, max: 0, sd: 0.0, tile_hi: 0.0, black: true, ..Uniform::default() };
        for u in &mut uni[..25] {
            *u = black;
        }
        let r = final_markers(&m, &uni, &shot, &[], 25, Rate { num: 25, den: 1 }, &tc25);
        assert!(r.len() == 1 && r[0].start == 31, "noir strict écarté {r:?}");
        uni[24] = Uniform { black: false, ..uni[24] };
        let r = final_markers(&m, &uni, &shot, &[], 25, Rate { num: 25, den: 1 }, &tc25);
        assert_eq!(r.len(), 2, "noir court gardé {r:?}");
        // Noir court entre deux fondus.
        let m = ledger_with(80, &[12..=21, 31..=54]);
        let mut uni = vec![Uniform { mean: 40.0, max: 100, sd: 10.0, tile_hi: 80.0, ..Uniform::default() }; 80];
        for u in &mut uni[11..=21] {
            *u = black;
        }
        for k in 1..=4 {
            uni[11 - k].mean = 4.0 * k as f64;
            uni[21 + k].mean = 4.0 * k as f64;
        }
        let r = final_markers(&m, &uni, &shot, &[], 25, Rate { num: 25, den: 1 }, &tc25);
        assert!(r.len() == 1 && r[0].start == 31, "fondus des deux côtés {r:?}");
        uni[22].mean = 40.0;
        let r = final_markers(&m, &uni, &shot, &[], 25, Rate { num: 25, den: 1 }, &tc25);
        assert_eq!(r.len(), 2, "un côté franc {r:?}");
    }

    /// Deux copies nettes à une seconde dans un plan court (`Test-Review89`).
    #[test]
    fn cadence_probable_sur_deux_copies() {
        let mut m: Vec<Pair> = (0..470).map(|_| pair(2.0, 4.0, 0.3)).collect();
        for f in [425usize, 449] {
            m[f - 1] = Pair { status: Status::RepeatVisual, context_median: 0.5, context_count: 12, mad: 0.015, ..m[f - 1] };
        }
        let uni = vec![Uniform { mean: 40.0, max: 100, sd: 10.0, tile_hi: 80.0, ..Uniform::default() }; 470];
        let r = final_markers(&m, &uni, &[(0, 411), (412, 469)], &[], 25, Rate { num: 25, den: 1 }, &tc25);
        assert!(r.len() == 1 && r[0].kind == "cadence" && (r[0].start, r[0].end) == (425, 450), "{r:?}");
        assert!(r[0].detail.starts_with("POSSIBLE REPEAT CADENCE\nObserved separation: 24 frames"), "{}", r[0].detail);
        m[448].mad = 0.4;
        let r = final_markers(&m, &uni, &[(0, 411), (412, 469)], &[], 25, Rate { num: 25, den: 1 }, &tc25);
        assert_eq!(r.len(), 2, "{r:?}");
    }

    #[test]
    fn nombres_comme_dotnet() {
        assert_eq!(num3(1.04), "1.04");
        assert_eq!(num3(26.0 / 25.0), "1.04");
        assert_eq!(num3(24000.0 / 1001.0), "23.976");
        assert_eq!(num3(30000.0 / 1001.0), "29.97");
        assert_eq!(num3(12.5), "12.5");
        assert_eq!(round3_even(8.0), 8.0);
        assert_eq!(Rate::of(23.976), Rate { num: 24000, den: 1001 });
        assert_eq!(Rate::of(25.0), Rate { num: 25, den: 1 });
    }

    fn texture(w: usize, h: usize, pos: f64) -> Vec<u8> {
        (0..w * h)
            .map(|p| {
                let (x, y) = ((p % w) as f64, (p / w) as f64);
                (110.0 + 50.0 * ((x + pos) * std::f64::consts::TAU / 40.0).sin() + 30.0 * (y * std::f64::consts::TAU / 37.0).cos()) as u8
            })
            .collect()
    }

    /// Chaîne complète sur des images : panoramique avec un arrêt de 10 images.
    #[test]
    fn panoramique_avec_arret() {
        let (w, h) = (320usize, 180usize);
        let mut a = TemporalAnalyzer::new(w, h, 1.0);
        let mut pos = 0.0;
        for i in 0..120 {
            if !(60..70).contains(&i) {
                pos += 2.0;
            }
            a.push(&texture(w, h, pos));
        }
        let r = analyze(&a, TcBase { fps: 25, drop: false }, 0, Rate { num: 25, den: 1 });
        let holds: Vec<&Event> = r.events.iter().filter(|e| e.check == "temporal.hold").collect();
        assert_eq!(holds.len(), 1, "{:?}", r.events);
        assert!((60..=61).contains(&holds[0].start_frame) && holds[0].end_frame == 69, "{:?}", holds[0]);
        assert_eq!(holds[0].severity, Severity::Warning);
        assert!(!r.events.iter().any(|e| e.check == "temporal.repeat"), "{:?}", r.events);
    }

    /// Panoramique lent et continu : aucune répétition (le défaut de la 0.5.x sur un long métrage).
    #[test]
    fn mouvement_lent_continu_sans_alerte() {
        let (w, h) = (320usize, 180usize);
        let mut a = TemporalAnalyzer::new(w, h, 1.0);
        for i in 0..150 {
            a.push(&texture(w, h, i as f64 * 0.15));
        }
        let r = analyze(&a, TcBase { fps: 24, drop: false }, 0, Rate { num: 24, den: 1 });
        assert!(!r.events.iter().any(|e| e.check == "temporal.repeat" || e.check == "temporal.hold"), "{:?}", r.events);
    }

    #[test]
    fn hauteur_de_decision() {
        assert_eq!(main_height(1920, 1080, 1.0), 144);
        assert_eq!(main_height(1920, 804, 1.0), 107);
        assert_eq!(main_height(1440, 1080, 4.0 / 3.0), 144);
    }

    #[test]
    fn decoupage_en_plans() {
        let mut lm = vec![1.0; 99];
        lm[29] = 60.0;
        lm[31] = 60.0; // trop près de la précédente : ignorée
        assert_eq!(build_shots(&lm, 100, 20.0), vec![(0, 29), (30, 99)]);
    }

    /// Images unies de 12 × 12 aux niveaux donnés, écarts = différences de niveau
    /// (`InsertionTestFrames` du script 11.6).
    fn tone_frames(levels: &[u8]) -> (Vec<Uniform>, Vec<f64>) {
        let u = levels.iter().map(|&l| Uniform::measure(&[l; 144], 12, 12)).collect();
        let m = levels.windows(2).map(|w| (w[1] as f64 - w[0] as f64).abs()).collect();
        (u, m)
    }

    fn expect_insert(levels: &[u8], want: Option<(Tone, i64, i64)>) {
        let (u, m) = tone_frames(levels);
        let got: Vec<(Tone, i64, i64)> = insertions(&u, &m).0.iter().map(|x| (x.tone, x.start, x.end)).collect();
        assert_eq!(got, want.into_iter().collect::<Vec<_>>(), "{levels:?}");
    }

    /// Autotests du script 11.6 (`TestInsertions`).
    #[test]
    fn insertions_autotests_11_6() {
        expect_insert(&[80, 80, 2, 80, 80], Some((Tone::Black, 2, 2)));
        expect_insert(&[80, 80, 2, 2, 100, 100], Some((Tone::Black, 2, 3)));
        expect_insert(&[80, 80, 16, 16, 80, 80], Some((Tone::Black, 2, 3)));
        expect_insert(&[80, 80, 16, 16, 16, 80, 80], None);
        expect_insert(&[80, 80, 2, 2, 2, 2, 2, 80, 80], Some((Tone::Black, 2, 6)));
        expect_insert(&[80, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 80], None);
        expect_insert(&[80, 50, 24, 12, 2, 12, 24, 50, 80], None);
        expect_insert(&[80, 45, 24, 2, 24, 45, 80], None);
        expect_insert(&[120, 120, 54, 54, 130, 130], Some((Tone::Solid, 2, 3)));
        expect_insert(&[80, 80, 182, 80, 80], Some((Tone::Solid, 2, 2)));
        expect_insert(&[80, 80, 255, 80, 80], Some((Tone::White, 2, 2)));
        expect_insert(&[80, 80, 128, 128, 128, 80, 80], None);
        expect_insert(&[2, 80, 80, 80, 2], None);
        expect_insert(&[8, 8, 2, 8, 8], None);
        // Point lumineux localisé : pas une image unie.
        let (mut u, m) = tone_frames(&[80, 80, 2, 80, 80]);
        let mut patch = [0u8; 144];
        patch[..6].fill(100);
        u[2] = Uniform::measure(&patch, 12, 12);
        assert!(insertions(&u, &m).0.is_empty());
        // Même luminance moyenne, mais la structure disparaît.
        let (mut u, mut m) = tone_frames(&[80, 80, 80, 80, 80]);
        let checker: Vec<u8> = (0..144).map(|j| if j % 2 == 0 { 30 } else { 130 }).collect();
        for (i, x) in u.iter_mut().enumerate() {
            if i != 2 {
                *x = Uniform::measure(&checker, 12, 12);
            }
        }
        m[1] = 50.0;
        m[2] = 50.0;
        let got = insertions(&u, &m).0;
        assert_eq!(got.iter().map(|x| (x.start, x.end)).collect::<Vec<_>>(), vec![(2, 2)]);
    }

    /// États par image, avec les mots du fichier `_insertions.csv`.
    #[test]
    fn etats_des_insertions() {
        let (u, m) = tone_frames(&[80, 2, 80, 80, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 80, 2]);
        let st = insertions(&u, &m).1;
        // Une image grise unie en tête de fichier : bord, pas jugée.
        assert_eq!(st[0], "range-edge");
        assert_eq!(st[1], "accepted");
        assert_eq!(st[4], "duration-reject");
        assert_eq!(st[16], "range-edge");
    }
}
