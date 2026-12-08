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
/// Image réduite historique (plans, motifs, noir).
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

    /// Analyseur rempli à partir de mesures déjà faites (paires 256 px, écarts 64 × 36, luminance
    /// par image) : sert à rejouer les fichiers de mesures de Manuel pour la validation.
    pub fn from_measures(pairs: Vec<Pair>, legacy: Vec<f64>, luma: Vec<f64>) -> Self {
        let mut a = TemporalAnalyzer::new(MAIN_W, 144, 1.0);
        a.frames = luma.into_iter().map(|l| Small { luma: l, uni: Uniform::default() }).collect();
        a.pairs = pairs;
        a.legacy = legacy;
        a
    }

    /// Ajoute les mesures d'uniformité de chaque image (fichier `_insertions.csv` de Manuel).
    pub fn with_uniform(mut self, uni: Vec<Uniform>) -> Self {
        for (f, u) in self.frames.iter_mut().zip(uni) {
            f.uni = u;
        }
        self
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

    /// Mesures d'uniformité par image (image de 256 px).
    pub fn uniform(&self) -> Vec<Uniform> {
        self.frames.iter().map(|f| f.uni).collect()
    }

    /// Mesures par paire, pour le réglage des seuils : (image, écart moyen, pire case, part
    /// changée, écart 64 × 36, luma).
    pub fn dump(&self) -> Vec<(i64, f64, f64, f64, f64, f64)> {
        self.pairs.iter().zip(&self.legacy).enumerate().map(|(i, (p, l))| (i as i64 + 1, p.mad, p.local, p.changed, *l, self.frames[i + 1].luma)).collect()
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
    PosterShort,
    PosterWeak,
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

/// Posterisation (« sample and hold ») : une phase de mouvement, puis des phases basses.
/// Fenêtres de `window` cycles ; `strong` : variante courte (4 cycles) plus exigeante.
fn scan_poster(lm: &[f64], shots: &[(i64, i64)], window: i64, strong: bool) -> Vec<PhaseSector> {
    let mut all = Vec::new();
    for &(s, e) in shots {
        let (lo, hi) = (s + 1, e);
        let mut shot: Vec<PhaseSector> = Vec::new();
        for p in 2..=12i64 {
            if hi - lo + 1 < window * p {
                continue;
            }
            for phase in 0..p {
                let a = lo + (phase - lo % p + p) % p;
                let count = (hi - a + 1) / p;
                if count < window {
                    continue;
                }
                let v: Vec<Vec<f64>> = (0..p).map(|j| (0..count).map(|c| lm[(a + c * p + j - 1) as usize]).collect()).collect();
                let good: Vec<bool> = (0..count as usize)
                    .map(|c| {
                        let max_low = (1..p as usize).map(|j| v[j][c]).fold(0.0, f64::max);
                        v[0][c] >= 0.25 && v[0][c] >= if strong { 3.0 } else { 2.0 } * max_low.max(0.015)
                    })
                    .collect();
                let mut prev: Option<usize> = None;
                for i in 0..=(count - window) as usize {
                    let hits: Vec<usize> = (0..window as usize).filter(|&c| good[i + c]).collect();
                    if hits.len() < if strong { window as usize } else { 5 } {
                        continue;
                    }
                    let win = i..i + window as usize;
                    let high = median(&v[0][win.clone()]);
                    let max_low = (1..p as usize).map(|j| median(&v[j][win.clone()])).fold(0.0, f64::max);
                    if high < 0.25 || high < if strong { 4.0 } else { 2.8 } * max_low.max(0.015) {
                        continue;
                    }
                    let (first, last) = (hits[0] as i64, *hits.last().unwrap() as i64);
                    let start = a + (i as i64 + first) * p - 1;
                    let end = a + (i as i64 + last + 1) * p - 1;
                    let support = hits.len() as f64 / window as f64;
                    match prev {
                        Some(k) if start <= shot[k].end + 1 => {
                            let x = &mut shot[k];
                            x.end = x.end.max(end);
                            x.score = x.score.min(support);
                            x.support = x.support.min(support);
                            x.cycles = (x.end - x.start) / p;
                        }
                        _ => {
                            let kind = if strong { PhaseKind::PosterShort } else { PhaseKind::Poster };
                            shot.push(PhaseSector { start, end, period: p, phase, cycles: last - first + 1, score: support, support, high, low: max_low, kind });
                            prev = Some(shot.len() - 1);
                        }
                    }
                }
            }
        }
        all.extend(keep_best(shot));
    }
    all.sort_by_key(|x| x.start);
    all
}

/// Motif long, cohérent et de faible amplitude, seulement dans un plan sans autre secteur.
fn scan_weak_poster(lm: &[f64], shots: &[(i64, i64)], primary: &[PhaseSector]) -> Vec<PhaseSector> {
    let mut out = Vec::new();
    for &(s, e) in shots {
        let (lo, hi) = (s + 1, e);
        if primary.iter().any(|o| o.start <= hi && o.end >= lo - 1) {
            continue;
        }
        let mut best: Option<PhaseSector> = None;
        for p in 2..=12i64 {
            for shift in 0..p {
                let a = lo + shift;
                let count = (hi - a + 1) / p;
                if count < 10 {
                    continue;
                }
                let v: Vec<Vec<f64>> = (0..p).map(|j| (0..count).map(|c| lm[(a + c * p + j - 1) as usize]).collect()).collect();
                let med: Vec<f64> = v.iter().map(|x| median(x)).collect();
                let mut peak = 0usize;
                for j in 1..p as usize {
                    if med[j] > med[peak] {
                        peak = j;
                    }
                }
                let low = (0..p as usize).filter(|&j| j != peak).map(|j| med[j]).fold(0.0, f64::max);
                if low > 0.35 || med[peak] < 1.10 * low.max(0.015) {
                    continue;
                }
                let hits = (0..count as usize).filter(|&c| (0..p as usize).all(|j| j == peak || v[peak][c] > v[j][c])).count();
                let support = hits as f64 / count as f64;
                if support < 0.90 {
                    continue;
                }
                let x = PhaseSector { start: a - 1, end: a + count * p - 1, period: p, phase: (a + peak as i64) % p, cycles: count, score: support * (count * p) as f64, support, high: med[peak], low, kind: PhaseKind::PosterWeak };
                if best.is_none_or(|b| x.score > b.score || (x.score == b.score && p < b.period)) {
                    best = Some(x);
                }
            }
        }
        out.extend(best);
    }
    out
}

/// Motifs périodiques de tout le fichier (script 11.4, `RecognizePatterns`).
pub fn recognize_patterns(lm: &[f64], shots: &[(i64, i64)], fps: i64) -> Vec<PhaseSector> {
    let primary = scan_poster(lm, shots, 6, false);
    let mut result = primary.clone();
    // Récupération courte (4 cycles forts) seulement dans les plans sans secteur.
    for &(s, e) in shots {
        if primary.iter().any(|x| x.start <= e && x.end >= s) {
            continue;
        }
        result.extend(scan_poster(lm, &[(s, e)], 4, true));
    }
    result.sort_by_key(|x| x.start);
    let weak = scan_weak_poster(lm, shots, &result);
    result.extend(weak);
    result.extend(scan_drops(lm, shots, fps));
    result.sort_by_key(|x| x.start);
    result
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

/// Décision complète sur des mesures déjà faites : plans, paires, motifs, blocs. Utilisée par
/// l'analyse et pour rejouer les mesures de Manuel (validation hors film).
pub fn classify(pairs: &mut [Pair], legacy: &[f64], shots: &[(i64, i64)], fps: i64) -> Vec<PhaseSector> {
    decide(pairs, shots, fps);
    let phases = recognize_patterns(legacy, shots, fps);
    validate_blocks(pairs, shots, &phases);
    phases
}

// ---------------------------------------------------------------------------------------------
// Marqueurs
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Repeat,
    Hold,
    Cadence,
    Poster,
    Drop,
    Complex,
    /// Insertion d'image unie (noir, blanc, autre ton).
    Insert,
}

impl Kind {
    fn temporal(self) -> bool {
        matches!(self, Kind::Repeat | Kind::Hold | Kind::Cadence)
    }
}

#[derive(Clone, Debug)]
struct Marker {
    kind: Kind,
    start: i64,
    end: i64,
    /// Copies observées (première, dernière image).
    runs: Vec<(i64, i64)>,
    interval: Option<i64>,
    label: String,
    detail: String,
    /// Paire isolée : médiane et nombre des voisines, rapport à la médiane.
    rel: Option<(f64, usize, f64)>,
    /// Ton de l'insertion (repère `Insert`).
    tone: Option<Tone>,
}

impl Marker {
    fn new(kind: Kind, start: i64, end: i64, label: impl Into<String>, detail: impl Into<String>) -> Self {
        Marker { kind, start, end, runs: Vec::new(), interval: None, label: label.into(), detail: detail.into(), rel: None, tone: None }
    }
}

/// Suite d'images répétées dans un plan.
#[derive(Clone, Debug)]
struct Run {
    shot: usize,
    start: i64,
    end: i64,
    /// Images identiques, source comprise.
    total: i64,
}

#[derive(Clone, Debug)]
struct Group {
    shot: usize,
    run_lens: Vec<i64>,
    interval: i64,
    pattern: String,
    start: i64,
    end: i64,
    runs: Vec<Run>,
}

fn cadence_pattern(run_len: i64, interval: i64, fps: i64) -> String {
    if run_len == 2 {
        if (interval - fps).abs() <= 1 {
            "regular cadence around 1 second".into()
        } else {
            "regular cadence / possible retime".into()
        }
    } else if run_len >= 3 {
        "slow retime cadence".into()
    } else {
        "cadence pattern".into()
    }
}

/// Cadences d'un plan : au moins 3 suites de même longueur à intervalle constant (± 1 image).
fn cadence_groups(runs: &[Run], fps: i64, max_frames: i64) -> Vec<Group> {
    let mut out = Vec::new();
    let mut used = vec![false; runs.len()];
    let mut lens: Vec<i64> = Vec::new();
    for r in runs {
        if !lens.contains(&r.total) {
            lens.push(r.total);
        }
    }
    for l in lens {
        let list: Vec<usize> = (0..runs.len()).filter(|&k| runs[k].total == l).collect();
        if list.len() < 3 {
            continue;
        }
        for i in 0..list.len() - 2 {
            if used[list[i]] {
                continue;
            }
            let base = runs[list[i + 1]].start - runs[list[i]].start;
            if base <= 0 || base > max_frames {
                continue;
            }
            let mut cand = vec![list[i]];
            for &k in &list[i + 1..] {
                if used[k] {
                    continue;
                }
                let iv = runs[k].start - runs[*cand.last().unwrap()].start;
                if iv > max_frames {
                    break;
                }
                if (iv - base).abs() <= 1 {
                    cand.push(k);
                } else if iv > base + 1 {
                    break;
                }
            }
            if cand.len() >= 3 {
                cand.iter().for_each(|&k| used[k] = true);
                let rs: Vec<Run> = cand.iter().map(|&k| runs[k].clone()).collect();
                out.push(Group { shot: rs[0].shot, run_lens: vec![l], interval: base, pattern: cadence_pattern(l, base, fps), start: rs[0].start, end: rs.last().unwrap().end, runs: rs });
            }
        }
    }
    out.sort_by_key(|g| g.start);
    out
}

/// Arrondi au pair le plus proche (comme `Math.Round` de .NET dans le script).
fn round_half_even(x: f64) -> i64 {
    let r = x.round();
    if (x - x.trunc()).abs() == 0.5 && (r as i64) % 2 != 0 {
        (r - x.signum()) as i64
    } else {
        r as i64
    }
}

fn join_groups(a: Group, b: Group, pattern: Option<String>) -> Group {
    let mut runs: Vec<Run> = a.runs.into_iter().chain(b.runs).collect();
    runs.sort_by_key(|r| r.start);
    runs.dedup_by_key(|r| r.start);
    let mut lens: Vec<i64> = runs.iter().map(|r| r.total).collect();
    lens.sort();
    lens.dedup();
    Group { shot: a.shot, interval: round_half_even((a.interval + b.interval) as f64 / 2.0), pattern: pattern.unwrap_or(a.pattern), start: a.start.min(b.start), end: a.end.max(b.end), runs, run_lens: lens }
}

/// Groupes voisins du même plan, même motif et même longueur, intervalle ± 1, trou ≤ `max_gap`.
fn merge_groups(mut groups: Vec<Group>, max_gap: i64) -> Vec<Group> {
    groups.sort_by_key(|g| g.start);
    let mut out: Vec<Group> = Vec::new();
    for g in groups {
        let join = out.last().is_some_and(|c| c.shot == g.shot && c.pattern == g.pattern && c.run_lens == g.run_lens && (c.interval - g.interval).abs() <= 1 && g.start - c.end <= max_gap);
        if join {
            let c = out.pop().unwrap();
            out.push(join_groups(c, g, None));
        } else {
            out.push(g);
        }
    }
    out
}

/// Familles qui se chevauchent (± 2 images) dans un plan, intervalle ± 1 : une seule cadence.
fn collapse_families(mut groups: Vec<Group>) -> Vec<Group> {
    groups.sort_by_key(|g| (g.shot, g.start, g.interval));
    let mut out: Vec<Group> = Vec::new();
    for g in groups {
        let join = out.last().is_some_and(|c| c.shot == g.shot && (c.interval - g.interval).abs() <= 1 && !(g.start > c.end + 2 || c.start > g.end + 2));
        if join {
            let c = out.pop().unwrap();
            let mixed = c.run_lens != g.run_lens || c.run_lens.len() > 1;
            let pattern = mixed.then(|| "mixed cadence / possible retime".to_string());
            out.push(join_groups(c, g, pattern));
        } else {
            out.push(g);
        }
    }
    out.sort_by_key(|g| g.start);
    out
}

/// Résultat de l'analyse temporelle.
pub struct TemporalResult {
    pub events: Vec<Event>,
    /// Plans détectés : (première image, dernière image).
    pub shots: Vec<(i64, i64)>,
    pub shot_count: usize,
    pub median_mad: f64,
}

fn shot_of(shots: &[(i64, i64)], a: i64, b: i64) -> Option<usize> {
    shots.iter().position(|s| a >= s.0 && b <= s.1)
}

pub fn analyze(a: &TemporalAnalyzer, base: TcBase, start_tc: i64) -> TemporalResult {
    let fps = base.fps.max(1) as i64;
    let tc = |f: i64| base.format(start_tc + f);
    let n = a.frame_count();
    if n < 2 {
        return TemporalResult { events: Vec::new(), shots: Vec::new(), shot_count: 0, median_mad: 0.0 };
    }
    let med = median(&a.legacy);
    let shot_thr = 20.0f64.max(med * 12.0);
    let shots = build_shots(&a.legacy, n, shot_thr);
    let mut m = a.pairs.clone();
    let phases = classify(&mut m, &a.legacy, &shots, fps);

    // Insertions d'images unies (noir, blanc, autre ton), sur l'image de 256 px.
    let uni: Vec<Uniform> = a.frames.iter().map(|x| x.uni).collect();
    let mads: Vec<f64> = a.pairs.iter().map(|p| p.mad).collect();
    let spatial: Vec<Marker> = insertions(&uni, &mads)
        .0
        .into_iter()
        .map(|x| {
            let label = match x.tone {
                Tone::Black => "Black frame insertion",
                Tone::White => "White frame insertion",
                Tone::Solid => "Uniform-tone frame insertion (solid colour candidate)",
            };
            let detail = format!(
                "{} frame(s), mean luma {:.1}, max {}; neighbours {:.1} / {:.1}; change in {:.1} / out {:.1} (reduced grey, colour not measured)",
                x.end - x.start + 1,
                x.avg,
                x.max,
                x.before,
                x.after,
                x.in_mad,
                x.out_mad
            );
            let mut mk = Marker::new(Kind::Insert, x.start, x.end, label, detail);
            mk.tone = Some(x.tone);
            mk
        })
        .collect();

    // Suites de répétitions par plan (une suite commence à la première copie : A-B-B-C, le
    // second B).
    let mut runs: Vec<Run> = Vec::new();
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
            runs.push(Run { shot: k, start: r0, end: f - 1, total: f - r0 + 1 });
        }
    }
    let max_cad = 50.min(fps * 2);
    let mut raw = Vec::new();
    for k in 0..shots.len() {
        let sr: Vec<Run> = runs.iter().filter(|r| r.shot == k).cloned().collect();
        if sr.len() >= 3 {
            raw.extend(cadence_groups(&sr, fps, max_cad));
        }
    }
    let groups = collapse_families(merge_groups(raw, (fps as f64 * 1.5) as i64));
    let in_group = |r: &Run| groups.iter().any(|g| g.runs.iter().any(|x| x.start == r.start));

    let mut review: Vec<Marker> = Vec::new();
    for r in runs.iter().filter(|r| !in_group(r)) {
        let extra = r.end - r.start + 1;
        let maxd = (r.start..=r.end).map(|f| m[(f - 1) as usize].mad).fold(0.0, f64::max);
        let mut mk = if extra >= 2 {
            Marker::new(Kind::Hold, r.start, r.end, "Freeze / frame hold", format!("{extra} copies of the frame before ({} identical frames), max difference {maxd:.3}", extra + 1))
        } else {
            Marker::new(Kind::Repeat, r.start, r.end, "Repeated frame", format!("copy of the frame before, difference {maxd:.3}"))
        };
        mk.runs = vec![(r.start, r.end)];
        if extra == 1 {
            let p = &m[(r.start - 1) as usize];
            mk.rel = Some((p.context_median, p.context_count, if p.context_median > 0.0 { p.mad / p.context_median } else { f64::NAN }));
        }
        review.push(mk);
    }
    for g in &groups {
        let mut mk = Marker::new(Kind::Cadence, g.start, g.end, format!("Repeated-frame cadence: {}", g.pattern), format!("{} repeats, every ~{} frames ({})", g.runs.len(), g.interval, if g.runs.len() >= 4 { "confirmed" } else { "probable" }));
        mk.runs = g.runs.iter().map(|r| (r.start, r.end)).collect();
        mk.interval = Some(g.interval);
        review.push(mk);
    }
    let posters: Vec<PhaseSector> = phases.iter().filter(|p| p.is_poster()).copied().collect();
    let drops: Vec<PhaseSector> = phases.iter().filter(|p| !p.is_poster()).copied().collect();
    let base_markers = review_base(review.into_iter().chain(spatial).collect(), &shots, &phases, fps);
    let markers = final_markers(base_markers, &posters, &drops, &shots, fps);

    let mut events: Vec<Event> = markers
        .into_iter()
        .map(|mk| {
            let (check, sev, exp) = match mk.kind {
                Kind::Repeat | Kind::Complex => ("temporal.repeat", Severity::Warning, false),
                Kind::Hold => ("temporal.hold", Severity::Warning, false),
                Kind::Cadence | Kind::Poster => ("temporal.cadence", Severity::Warning, false),
                Kind::Drop => ("temporal.dropped_cadence", Severity::Warning, true),
                // Tous tons : avertissement à revoir à la main (Manuel, 8 déc. 2026 : seuils des tons
                // autres que le noir gardés tels quels, à affiner plus tard si besoin).
                Kind::Insert => ("temporal.single_frame", Severity::Warning, false),
            };
            Event {
                check: check.into(),
                severity: sev,
                start_frame: mk.start,
                end_frame: mk.end,
                tc_in: tc(mk.start),
                tc_out: tc(mk.end),
                label: mk.label,
                detail: mk.detail,
                experimental: exp,
                track: None,
                channel: None,
                thumbnail: None,
                id: 0,
                ignored: false,
                occurrences: if mk.runs.len() > 1 { mk.runs } else { Vec::new() },
            }
        })
        .collect();
    events.sort_by_key(|e| e.start_frame);
    TemporalResult { events, shot_count: shots.len(), shots, median_mad: med }
}

/// Présentation (script 11.6, `Get-Review89Base`) : répétitions couvertes par une insertion
/// (image source comprise) retirées ;
/// deux répétitions nettes à une seconde d'écart dans un plan court = cadence ; une cadence
/// régulière qui finit près d'un bord du plan s'étend jusqu'à lui (zone à revoir, pas de copie
/// inventée).
fn review_base(original: Vec<Marker>, shots: &[(i64, i64)], phases: &[PhaseSector], fps: i64) -> Vec<Marker> {
    let blacks: Vec<(i64, i64)> = original.iter().filter(|m| m.kind == Kind::Insert).map(|m| (m.start, m.end)).collect();
    let remaining = original.into_iter().filter(|m| !(matches!(m.kind, Kind::Hold | Kind::Repeat) && blacks.iter().any(|b| b.0 < m.start && b.1 >= m.end)));
    let mut result = Vec::new();
    let mut by_shot: Vec<Vec<Marker>> = vec![Vec::new(); shots.len()];
    for m in remaining {
        match shot_of(shots, m.start, m.end) {
            Some(k) => by_shot[k].push(m),
            None => result.push(m),
        }
    }
    for (k, mut items) in by_shot.into_iter().enumerate() {
        let shot = shots[k];
        items.sort_by_key(|m| (m.start, m.end));
        let other_phase: Vec<&PhaseSector> = phases.iter().filter(|p| p.start <= shot.1 && p.end >= shot.0).collect();
        let temporal: Vec<&Marker> = items.iter().filter(|m| m.kind.temporal()).collect();
        if temporal.len() == 2 && items.len() == 2 && other_phase.is_empty() {
            let (x, y) = (temporal[0], temporal[1]);
            let period = y.start - x.start;
            let strong = |m: &Marker| m.rel.is_some_and(|(med, cnt, ratio)| cnt >= 4 && med >= 0.06 && ratio <= 0.15);
            if x.kind == Kind::Repeat && y.kind == Kind::Repeat && x.end == x.start && y.end == y.start && [24, 25, 30].contains(&fps) && (period - fps).abs() <= 1 && x.start - period <= shot.0 && y.start + period > shot.1 && strong(x) && strong(y) {
                let mut mk = Marker::new(Kind::Cadence, shot.0, shot.1, "Repeated-frame cadence: possible near-one-second repeat in a short shot", format!("two repeats only, {period} frames apart; no room for another in the shot"));
                mk.runs = vec![(x.start, x.end), (y.start, y.end)];
                mk.interval = Some(period);
                result.push(mk);
                continue;
            }
        }
        for i in 0..items.len() {
            let m = &items[i];
            if m.kind != Kind::Cadence || m.interval.is_none() || m.runs.len() < 3 {
                result.push(m.clone());
                continue;
            }
            let gaps: Vec<i64> = m.runs.windows(2).map(|w| w[1].0 - w[0].0).collect();
            let (min_gap, max_gap) = (*gaps.iter().min().unwrap(), *gaps.iter().max().unwrap());
            if min_gap < 1 || max_gap - min_gap > 1 {
                result.push(m.clone());
                continue;
            }
            let (mut start, mut end) = (m.start, m.end);
            if m.start - shot.0 <= max_gap {
                let blocked = items.iter().enumerate().any(|(j, o)| j != i && o.start < m.start && o.end >= shot.0);
                let phase_blocked = other_phase.iter().any(|p| p.start < m.start && p.end >= shot.0);
                if !blocked && !phase_blocked {
                    start = shot.0;
                }
            }
            if shot.1 - m.end < max_gap {
                let blocked = items.iter().enumerate().any(|(j, o)| j != i && o.start <= shot.1 && o.end > m.end);
                let phase_blocked = other_phase.iter().any(|p| p.start <= shot.1 && p.end > m.end);
                if !blocked && !phase_blocked {
                    end = shot.1;
                }
            }
            let mut mk = m.clone();
            mk.start = start;
            mk.end = end;
            result.push(mk);
        }
    }
    result
}

/// Marqueurs finaux (script 11.4, `Get-Temporal89Markers`) : secteurs de posterisation regroupés
/// par plan (avec les répétitions qu'ils expliquent), images retirées, puis passages denses
/// d'alertes temporelles regroupés en « motif complexe ».
fn final_markers(original: Vec<Marker>, posters: &[PhaseSector], drops: &[PhaseSector], shots: &[(i64, i64)], fps: i64) -> Vec<Marker> {
    struct PGroup {
        shot: usize,
        period: i64,
        start: i64,
        end: i64,
        spans: Vec<PhaseSector>,
    }
    let mut used = vec![false; original.len()];
    let mut result: Vec<Marker> = Vec::new();
    // Groupes : même plan, même période, trou d'une seconde au plus.
    let mut groups: Vec<PGroup> = Vec::new();
    let mut sorted: Vec<PhaseSector> = posters.to_vec();
    sorted.sort_by_key(|p| (p.start, p.end));
    for p in sorted {
        let Some(k) = shots.iter().position(|s| p.start >= s.0 && p.end <= s.1) else { continue };
        match groups.last_mut() {
            Some(g) if g.shot == k && g.period == p.period && p.start - g.end - 1 <= fps => {
                g.end = p.end;
                g.spans.push(p);
            }
            _ => groups.push(PGroup { shot: k, period: p.period, start: p.start, end: p.end, spans: vec![p] }),
        }
    }
    for g in groups {
        let shot = shots[g.shot];
        let mut repeat_phase = std::collections::HashSet::new();
        let mut covered = 0;
        for p in &g.spans {
            covered += p.end - p.start + 1;
            for f in p.start + 1..=p.end {
                if f % p.period != p.phase {
                    repeat_phase.insert(f);
                }
            }
        }
        let mut members: Vec<(i64, i64)> = Vec::new();
        for (i, m) in original.iter().enumerate() {
            if used[i] || !m.kind.temporal() || m.start < shot.0 || m.end > shot.1 {
                continue;
            }
            let frames: Vec<i64> = if m.runs.is_empty() { (m.start..=m.end).collect() } else { m.runs.iter().flat_map(|r| r.0..=r.1).collect() };
            if !frames.is_empty() && frames.iter().all(|f| repeat_phase.contains(f)) {
                used[i] = true;
                members.extend(if m.runs.is_empty() { vec![(m.start, m.end)] } else { m.runs.clone() });
            }
        }
        let rate = fps as f64 / g.period as f64;
        let coverage = 100.0 * covered as f64 / (shot.1 - shot.0 + 1) as f64;
        let (mut rs, mut re) = (g.start, g.end);
        if coverage >= 80.0 {
            if g.start - shot.0 < g.period {
                let conflict = original.iter().enumerate().any(|(i, o)| !used[i] && o.start < g.start && o.end >= shot.0) || drops.iter().any(|d| d.start < g.start && d.end >= shot.0);
                if !conflict {
                    rs = shot.0;
                }
            }
            if shot.1 - g.end < g.period {
                let conflict = original.iter().enumerate().any(|(i, o)| !used[i] && o.start <= shot.1 && o.end > g.end) || drops.iter().any(|d| d.start <= shot.1 && d.end > g.end);
                if !conflict {
                    re = shot.1;
                }
            }
        }
        let mut mk = Marker::new(
            Kind::Poster,
            rs,
            re,
            format!("Periodic pattern: posterization or retime (~{rate:.2} fps effective)"),
            format!(
                "one new image every {} frames, {} window(s), {coverage:.0} % of the shot; intent unknown{}",
                g.period,
                g.spans.len(),
                if members.is_empty() { String::new() } else { format!(", {} repeat(s) included", members.len()) }
            ),
        );
        members.sort();
        mk.runs = members;
        result.push(mk);
    }
    for p in drops {
        let origin = if fps == 24 && p.period == 24 { 25 } else { 30 };
        let mut mk = Marker::new(Kind::Drop, p.start, p.end, format!("Periodic motion peaks (possible {origin} to {fps} fps conversion)"), format!("one jump every {} frames, {:.0} % of cycles; motion peaks only, source rate not confirmed", p.period, 100.0 * p.support));
        mk.interval = Some(p.period);
        result.push(mk);
    }
    for (i, m) in original.into_iter().enumerate() {
        if !used[i] {
            result.push(m);
        }
    }
    // Passages denses d'alertes temporelles d'un plan : un seul repère « motif complexe ».
    result.sort_by_key(|m| (m.start, m.end, m.kind));
    let mut output = Vec::new();
    let mut by_shot: Vec<Vec<Marker>> = vec![Vec::new(); shots.len()];
    for m in result {
        match (m.kind.temporal(), shot_of(shots, m.start, m.end)) {
            (true, Some(k)) => by_shot[k].push(m),
            _ => output.push(m),
        }
    }
    for items in by_shot {
        let mut cluster: Vec<Marker> = Vec::new();
        let mut last_end = -1;
        for m in items {
            if !cluster.is_empty() && m.start - (last_end + 1) > fps {
                flush_cluster(std::mem::take(&mut cluster), &mut output, fps);
                last_end = -1;
            }
            last_end = last_end.max(m.end);
            cluster.push(m);
        }
        flush_cluster(cluster, &mut output, fps);
    }
    output
}

fn flush_cluster(cluster: Vec<Marker>, out: &mut Vec<Marker>, fps: i64) {
    if cluster.is_empty() {
        return;
    }
    let a = cluster[0].start;
    let b = cluster.iter().map(|m| m.end).max().unwrap();
    let mut kinds: Vec<Kind> = cluster.iter().map(|m| m.kind).collect();
    kinds.sort();
    kinds.dedup();
    let seconds = (b - a + 1) as f64 / fps as f64;
    let n = cluster.len();
    if ((n >= 8 && kinds.len() >= 2) || n >= 12) && n as f64 / seconds.max(1.0) >= 0.8 {
        let mut mk = Marker::new(Kind::Complex, a, b, "Complex temporal pattern (manual review)", format!("{n} repeat markers in {seconds:.1} s"));
        mk.runs = cluster.iter().map(|m| (m.start, m.end)).collect();
        out.push(mk);
    } else {
        out.extend(cluster);
    }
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

    #[test]
    fn motifs_periodiques() {
        let n = 96i64;
        let lm: Vec<f64> = (1..n).map(|i| if i % 3 == 0 { 1.5 } else { 0.20 }).collect();
        let p = scan_poster(&lm, &[(0, n - 1)], 6, false);
        assert!(p.len() == 1 && p[0].period == 3 && p[0].end - p[0].start >= 85, "{p:?}");
        let lm: Vec<f64> = (1..n).map(|i| if i % 3 == 0 { 0.235 } else { 0.20 }).collect();
        let w = scan_weak_poster(&lm, &[(0, n - 1)], &[]);
        assert!(w.len() == 1 && w[0].period == 3, "{w:?}");
        let lm: Vec<f64> = (1..n).map(|i| if i % 4 == 0 { 2.0 } else { 1.0 }).collect();
        assert!(scan_poster(&lm, &[(0, n - 1)], 6, false).is_empty());
        let d = scan_drops(&lm, &[(0, n - 1)], 24);
        assert!(!d.is_empty() && d[0].period == 4, "{d:?}");
        let lm = vec![0.05; (n - 1) as usize];
        assert!(scan_drops(&lm, &[(0, n - 1)], 24).is_empty());
        assert!(scan_poster(&lm, &[(0, n - 1)], 6, false).is_empty());
        // Plan court : 4 cycles forts récupérés.
        let lm: Vec<f64> = (1..=13).map(|i| if i % 3 == 1 { 2.0 } else { 0.2 }).collect();
        assert!(scan_poster(&lm, &[(0, 13)], 6, false).is_empty());
        let r = scan_poster(&lm, &[(0, 13)], 4, true);
        assert!(r.len() == 1 && r[0].period == 3, "{r:?}");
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
        let r = analyze(&a, TcBase { fps: 25, drop: false }, 0);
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
        let r = analyze(&a, TcBase { fps: 24, drop: false }, 0);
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

    #[test]
    fn arrondi_comme_dotnet() {
        assert_eq!(round_half_even(4.5), 4);
        assert_eq!(round_half_even(5.5), 6);
        assert_eq!(round_half_even(5.4), 5);
    }
}
