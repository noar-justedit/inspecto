//! Netteté (mise au point) et détection d'image agrandie (upscale). Expérimental.
//!
//! Mise au point (d'après Manuel López) : avec un grand capteur, une bonne part de l'image est
//! floue volontairement. On ne juge donc pas l'image entière : elle est découpée en une grille de
//! cases (GRID_W × GRID_H) ; la netteté de chaque case est la part de détail fin dans sa texture
//! (variance du Laplacien / variance des pixels, sur l'image réduite de moitié pour atténuer le
//! grain), et seulement si la case a assez de texture pour en juger. La netteté d'une image est
//! celle de sa meilleure zone (bloc de 2 × 2 cases). Un visage net sur un fond flou est une image
//! nette.
//!
//! Alertes, prudentes (Manuel : peu d'alertes, mais sûres) :
//! - dans un plan : la meilleure zone reste molle au moins `sharpness.min_s` secondes par rapport
//!   aux meilleures images du plan (une bascule de point plus courte ne compte pas) ;
//! - plan entier mou : aucune zone nette de tout le plan alors que l'image a de la texture ;
//! - entre fichiers : prise plus molle que les autres prises du même plan (`analyze::batch_checks`) ;
//! - visage flou alors qu'une autre zone est nette (`faces.rs`).
//!
//! Upscale : variance du Laplacien du centre de l'image à pleine résolution et à demi-résolution ;
//! une image agrandie n'a presque pas de détail plus fin que sa définition d'origine.

use crate::event::{runs, Event, Severity, TcCtx};

pub const SAMPLE_EVERY: i64 = 2;

/// Garder les mesures image par image dans le rapport (`--dump-sharpness`), pour régler les seuils.
pub static DUMP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub const GRID_W: usize = 8;
pub const GRID_H: usize = 6;
/// Écart type minimal (niveaux 8 bits) pour qu'une case ait assez de texture pour être jugée.
pub const TEXTURE_STD: f32 = 6.0;
/// Il faut au moins ce nombre de cases texturées pour juger une image.
pub const MIN_TEXTURED: usize = 6;

#[derive(Clone, Debug)]
pub struct Sample {
    pub frame: i64,
    pub lap: f64,
    pub lap_half: f64,
    pub luma: f64,
    /// Netteté de la meilleure zone (None : pas assez de texture pour juger).
    pub focus: Option<f64>,
    /// Netteté de chaque case, ligne par ligne (NaN : case sans assez de texture).
    pub tiles: [f32; GRID_W * GRID_H],
}

/// Variance du Laplacien. Les pixels sont des niveaux entiers ou des moyennes de 4 niveaux
/// (multiples de 1/4) : chaque Laplacien, son carré et toutes les sommes partielles sont exacts
/// en f64 (bien sous 2^53 même en 8K). L'ordre des additions ne change donc rien, et le calcul
/// en bandes sur plusieurs cœurs donne le même résultat au bit près qu'en un seul fil.
fn lap_var(px: &[f32], w: usize, h: usize) -> f64 {
    if w < 3 || h < 3 {
        return 0.0;
    }
    let band = |y0: usize, y1: usize| {
        let (mut s, mut s2, mut n) = (0f64, 0f64, 0f64);
        for y in y0..y1 {
            for x in 1..w - 1 {
                let c = px[y * w + x];
                let l = (px[(y - 1) * w + x] + px[(y + 1) * w + x] + px[y * w + x - 1] + px[y * w + x + 1] - 4.0 * c) as f64;
                s += l;
                s2 += l * l;
                n += 1.0;
            }
        }
        (s, s2, n)
    };
    use rayon::prelude::*;
    let (threads, per) = crate::frames::bands(w * h, crate::frames::PARALLEL_MIN, h - 2);
    let parts: Vec<(f64, f64, f64)> = if threads <= 1 {
        vec![band(1, h - 1)]
    } else {
        let spans: Vec<(usize, usize)> = (0..threads).map(|k| (1 + k * per, (1 + (k + 1) * per).min(h - 1))).filter(|(a, b)| a < b).collect();
        spans.into_par_iter().map(|(a, b)| band(a, b)).collect()
    };
    let (s, s2, n) = parts.iter().fold((0f64, 0f64, 0f64), |a, p| (a.0 + p.0, a.1 + p.1, a.2 + p.2));
    let m = s / n;
    s2 / n - m * m
}

pub fn measure(luma: &[u8], w: usize, h: usize) -> (f64, f64, f64) {
    let (x0, y0) = (w / 6, h / 6);
    let (cw, ch) = (w - 2 * x0, h - 2 * y0);
    let mut full = Vec::with_capacity(cw * ch);
    let mut sum = 0f64;
    for y in y0..y0 + ch {
        for x in x0..x0 + cw {
            let v = luma[y * w + x] as f32;
            sum += v as f64;
            full.push(v);
        }
    }
    let (hw, hh) = (cw / 2, ch / 2);
    let mut half = Vec::with_capacity(hw * hh);
    for y in 0..hh {
        for x in 0..hw {
            let i = 2 * y * cw + 2 * x;
            half.push((full[i] + full[i + 1] + full[i + cw] + full[i + cw + 1]) / 4.0);
        }
    }
    (lap_var(&full, cw, ch), lap_var(&half, hw, hh), sum / (cw * ch) as f64)
}

/// Netteté d'une région d'une image en niveaux de gris (f32) : variance du Laplacien rapportée à
/// la variance des pixels. None si la région n'a pas assez de texture.
pub fn region_focus(px: &[f32], w: usize, x0: usize, y0: usize, rw: usize, rh: usize) -> Option<f64> {
    if rw < 4 || rh < 4 {
        return None;
    }
    let mut buf = Vec::with_capacity(rw * rh);
    let (mut s, mut s2) = (0f64, 0f64);
    for y in y0..y0 + rh {
        for x in x0..x0 + rw {
            let v = px[y * w + x];
            buf.push(v);
            s += v as f64;
            s2 += (v as f64) * (v as f64);
        }
    }
    let n = (rw * rh) as f64;
    let var = s2 / n - (s / n) * (s / n);
    if var < (TEXTURE_STD * TEXTURE_STD) as f64 {
        return None;
    }
    Some(lap_var(&buf, rw, rh) / var)
}

/// Image réduite de moitié (moyenne de 2 × 2), en f32.
pub fn half_res(luma: &[u8], w: usize, h: usize) -> (Vec<f32>, usize, usize) {
    let (hw, hh) = (w / 2, h / 2);
    let mut out = Vec::with_capacity(hw * hh);
    for y in 0..hh {
        for x in 0..hw {
            let i = 2 * y * w + 2 * x;
            out.push((luma[i] as f32 + luma[i + 1] as f32 + luma[i + w] as f32 + luma[i + w + 1] as f32) / 4.0);
        }
    }
    (out, hw, hh)
}

/// Grille de netteté d'une image (cases ligne par ligne) et netteté de sa meilleure zone.
pub fn grid(px: &[f32], w: usize, h: usize) -> ([f32; GRID_W * GRID_H], Option<f64>) {
    let (tw, th) = (w / GRID_W, h / GRID_H);
    let mut tiles = [f32::NAN; GRID_W * GRID_H];
    let row = |ty: usize, out: &mut [f32]| {
        for (tx, t) in out.iter_mut().enumerate() {
            if let Some(v) = region_focus(px, w, tx * tw, ty * th, tw, th) {
                *t = v as f32;
            }
        }
    };
    if w * h >= crate::frames::PARALLEL_MIN / 4 && crate::frames::workers() > 1 {
        // Une rangée de cases par tâche : chaque case est indépendante.
        use rayon::prelude::*;
        tiles.par_chunks_mut(GRID_W).enumerate().for_each(|(ty, out)| row(ty, out));
    } else {
        for (ty, out) in tiles.chunks_mut(GRID_W).enumerate() {
            row(ty, out);
        }
    }
    (tiles, best_zone(&tiles))
}

/// Meilleure zone : moyenne la plus haute d'un bloc de 2 × 2 cases dont au moins 3 sont
/// texturées. None si l'image a moins de MIN_TEXTURED cases texturées.
pub fn best_zone(tiles: &[f32; GRID_W * GRID_H]) -> Option<f64> {
    if tiles.iter().filter(|v| !v.is_nan()).count() < MIN_TEXTURED {
        return None;
    }
    let mut best: Option<f64> = None;
    for ty in 0..GRID_H - 1 {
        for tx in 0..GRID_W - 1 {
            let v: Vec<f64> = [(tx, ty), (tx + 1, ty), (tx, ty + 1), (tx + 1, ty + 1)]
                .iter()
                .map(|&(x, y)| tiles[y * GRID_W + x])
                .filter(|v| !v.is_nan())
                .map(|v| v as f64)
                .collect();
            if v.len() >= 3 {
                let m = v.iter().sum::<f64>() / v.len() as f64;
                best = Some(best.map_or(m, |b: f64| b.max(m)));
            }
        }
    }
    best
}

/// Réglages des alertes de mise au point.
pub struct FocusRules {
    /// Part de la netteté des meilleures images du plan sous laquelle une image est molle.
    pub drop: f64,
    /// Durée minimale d'une perte de netteté, en secondes.
    pub min_s: f64,
    /// Netteté de la meilleure zone sous laquelle un plan entier est mou (0 : jamais).
    pub global_min: f64,
}

#[derive(Default)]
pub struct SharpnessAnalyzer {
    pub samples: Vec<Sample>,
}

impl SharpnessAnalyzer {
    pub fn wants(frame: i64) -> bool {
        frame % SAMPLE_EVERY == 0
    }

    pub fn push(&mut self, frame: i64, luma: &[u8], w: usize, h: usize) {
        // Mesure du centre et grille de netteté en même temps : deux calculs indépendants.
        let ((lap, lap_half, y), (tiles, focus)) = rayon::join(
            || measure(luma, w, h),
            || {
                let (px, hw, hh) = half_res(luma, w, h);
                grid(&px, hw, hh)
            },
        );
        self.samples.push(Sample { frame, lap, lap_half, luma: y, focus, tiles });
    }

    /// Netteté médiane de la meilleure zone (images éclairées et jugeables), pour comparer les prises.
    pub fn score(&self) -> Option<f64> {
        let mut v: Vec<f64> = self.samples.iter().filter(|s| s.luma > 25.0).filter_map(|s| s.focus).collect();
        if v.len() < 5 {
            return None;
        }
        v.sort_by(|a, b| a.total_cmp(b));
        Some(v[v.len() / 2])
    }

    /// Rapport médian entre le détail fin (pleine résolution) et le détail moyen (demi-résolution).
    pub fn detail_ratio(&self) -> Option<f64> {
        let mut v: Vec<f64> = self.samples.iter().filter(|s| s.luma > 25.0 && s.lap_half > 1.0).map(|s| s.lap / s.lap_half).collect();
        if v.len() < 5 {
            return None;
        }
        v.sort_by(|a, b| a.total_cmp(b));
        Some(v[v.len() / 2])
    }

    /// Images jugeables d'un plan, sans les passages nettement plus sombres (fondus).
    fn usable(&self, a: i64, b: i64) -> Vec<(i64, f64)> {
        let all: Vec<&Sample> = self.samples.iter().filter(|s| s.frame >= a && s.frame <= b && s.luma > 25.0).collect();
        if all.is_empty() {
            return Vec::new();
        }
        let mut lum: Vec<f64> = all.iter().map(|s| s.luma).collect();
        lum.sort_by(|x, y| x.total_cmp(y));
        let lum_med = lum[lum.len() / 2];
        all.into_iter().filter(|s| s.luma >= 0.75 * lum_med).filter_map(|s| s.focus.map(|f| (s.frame, f))).collect()
    }

    /// Pertes de mise au point durables dans un plan, et plans mous d'un bout à l'autre.
    pub fn focus_events(&self, shots: &[(i64, i64)], ctx: &TcCtx, rules: &FocusRules) -> Vec<Event> {
        let mut ev = Vec::new();
        let min_len = (rules.min_s * ctx.rate).round().max(1.0) as i64;
        for &(a, b) in shots {
            let len = b - a + 1;
            if len < min_len {
                continue;
            }
            let ss = self.usable(a, b);
            // Il faut que la plupart des images soient jugeables (texture suffisante).
            let wanted = (len / SAMPLE_EVERY).max(1) as usize;
            if ss.len() < 8 || ss.len() * 10 < wanted * 6 {
                continue;
            }
            let mut v: Vec<f64> = ss.iter().map(|s| s.1).collect();
            v.sort_by(|x, y| x.total_cmp(y));
            let reference = v[(v.len() * 9 / 10).min(v.len() - 1)];
            let median = v[v.len() / 2];
            // Plan mou d'un bout à l'autre : même ses meilleures images n'ont aucune zone nette.
            if rules.global_min > 0.0 && reference < rules.global_min {
                ev.push(
                    ctx.event("sharpness", Severity::Warning, a, b, "Soft focus over the whole shot", format!("no sharp area in the shot (best area {reference:.3}, median {median:.3}, threshold {:.3})", rules.global_min))
                        .experimental(),
                );
                continue;
            }
            // Mesure lissée (médiane sur une seconde) : une image plus nette au milieu d'un passage
            // flou (mouvement, détail qui passe) ne coupe pas le passage. Deux passages flous
            // séparés de moins de 2 s n'en font qu'un. Vérifié sur des rushes de Manuel (cuisine,
            // caméra à l'épaule) : un passage hors point de 25 s était signalé sur 7,5 s seulement.
            let half = (ctx.rate / 2.0).round() as i64;
            let smooth: Vec<(i64, f64)> = ss
                .iter()
                .map(|&(f, _)| {
                    let mut w: Vec<f64> = ss.iter().filter(|s| (s.0 - f).abs() <= half).map(|s| s.1).collect();
                    w.sort_by(|x, y| x.total_cmp(y));
                    (f, w[w.len() / 2])
                })
                .collect();
            let low: Vec<i64> = smooth.iter().filter(|s| s.1 < rules.drop * reference).map(|s| s.0).collect();
            let gap = (2.0 * ctx.rate).round() as i64;
            for (x, y) in runs(&low, gap) {
                if y - x + 1 >= min_len {
                    let worst = smooth.iter().filter(|s| s.0 >= x && s.0 <= y).map(|s| s.1).fold(f64::MAX, f64::min);
                    let share = (y - x + 1) as f64 / len as f64 * 100.0;
                    ev.push(
                        ctx.event(
                            "sharpness",
                            Severity::Warning,
                            x,
                            y,
                            "Loss of focus within the shot",
                            format!("no area sharper than {:.0} % of the shot's best frames, for {:.1} s ({share:.0} % of the shot)", worst / reference * 100.0, (y - x + 1) as f64 / ctx.rate),
                        )
                        .experimental(),
                    );
                }
            }
        }
        ev
    }

    /// Mesures pour réglage (`--dump-sharpness`) : une ligne CSV par image mesurée.
    pub fn dump_csv(&self, ctx: &TcCtx) -> String {
        let mut out = String::from("frame,tc,luma,focus");
        for i in 0..GRID_W * GRID_H {
            out.push_str(&format!(",t{}_{}", i / GRID_W, i % GRID_W));
        }
        out.push('\n');
        for s in &self.samples {
            out.push_str(&format!("{},{},{:.1},{}", s.frame, ctx.tc(s.frame), s.luma, s.focus.map(|f| format!("{f:.4}")).unwrap_or_default()));
            for t in s.tiles {
                if t.is_nan() {
                    out.push(',');
                } else {
                    out.push_str(&format!(",{t:.4}"));
                }
            }
            out.push('\n');
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Laplacien de référence, en un seul fil, sans découpage en bandes.
    fn lap_var_one(px: &[f32], w: usize, h: usize) -> f64 {
        let (mut s, mut s2, mut n) = (0f64, 0f64, 0f64);
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let c = px[y * w + x];
                let l = (px[(y - 1) * w + x] + px[(y + 1) * w + x] + px[y * w + x - 1] + px[y * w + x + 1] - 4.0 * c) as f64;
                s += l;
                s2 += l * l;
                n += 1.0;
            }
        }
        let m = s / n;
        s2 / n - m * m
    }

    /// Calcul sur plusieurs cœurs : mêmes nombres, au bit près, qu'en un seul fil.
    #[test]
    fn plusieurs_coeurs_resultat_identique() {
        let (w, h) = (1920usize, 1080usize);
        let img = texture(w, h, 1);
        let px: Vec<f32> = img.iter().map(|&v| v as f32).collect();
        assert_eq!(lap_var(&px, w, h).to_bits(), lap_var_one(&px, w, h).to_bits());
        // Découpages imposés, quel que soit le nombre de cœurs de la machine de test.
        for n in [2, 3, 7, 16] {
            let v = crate::frames::tests::with_bands(n, || lap_var(&px, w, h));
            assert_eq!(v.to_bits(), lap_var_one(&px, w, h).to_bits(), "{n} bandes");
        }
        let (hp0, hw0, hh0) = half_res(&img, w, h);
        assert_eq!(lap_var(&hp0, hw0, hh0).to_bits(), lap_var_one(&hp0, hw0, hh0).to_bits());
        let (hp, hw, hh) = half_res(&img, w, h);
        let (tiles, focus) = grid(&hp, hw, hh);
        let (tw, th) = (hw / GRID_W, hh / GRID_H);
        for ty in 0..GRID_H {
            for tx in 0..GRID_W {
                let one = region_focus(&hp, hw, tx * tw, ty * th, tw, th).map(|v| v as f32).unwrap_or(f32::NAN);
                assert_eq!(tiles[ty * GRID_W + tx].to_bits(), one.to_bits());
            }
        }
        assert_eq!(focus, best_zone(&tiles));
    }

    fn texture(w: usize, h: usize, blur: usize) -> Vec<u8> {
        let base: Vec<u8> = (0..w * h).map(|i| ((i * 2654435761usize) >> 7) as u8).collect();
        if blur == 0 {
            return base;
        }
        // Flou en boîte horizontal et vertical.
        let mut out = base.clone();
        for y in blur..h - blur {
            for x in blur..w - blur {
                let mut s = 0u32;
                let mut n = 0u32;
                for dy in 0..=2 * blur {
                    for dx in 0..=2 * blur {
                        s += base[(y + dy - blur) * w + x + dx - blur] as u32;
                        n += 1;
                    }
                }
                out[y * w + x] = (s / n) as u8;
            }
        }
        out
    }

    fn as_f32(v: &[u8]) -> Vec<f32> {
        v.iter().map(|&x| x as f32).collect()
    }

    #[test]
    fn la_meilleure_zone_ignore_le_fond_flou() {
        // Image floue partout sauf un quart net : la meilleure zone est nette.
        let (w, h) = (480, 360);
        // Damier de cases de 7 px (des bords francs), net ou flouté.
        let checker: Vec<u8> = (0..w * h).map(|i| if ((i % w) / 7 + (i / w) / 7) % 2 == 0 { 60 } else { 190 }).collect();
        let blur = |src: &[u8], r: usize| -> Vec<u8> {
            let mut out = src.to_vec();
            for y in r..h - r {
                for x in r..w - r {
                    let mut s = 0u32;
                    for dy in 0..=2 * r {
                        for dx in 0..=2 * r {
                            s += src[(y + dy - r) * w + x + dx - r] as u32;
                        }
                    }
                    out[y * w + x] = (s / ((2 * r + 1) * (2 * r + 1)) as u32) as u8;
                }
            }
            out
        };
        let sharp = checker.clone();
        let soft = blur(&checker, 3);
        let mixed: Vec<u8> = (0..w * h).map(|i| if (i % w) < w / 4 && (i / w) < h / 3 { sharp[i] } else { soft[i] }).collect();
        let (_, f_sharp) = grid(&as_f32(&sharp), w, h);
        let (_, f_soft) = grid(&as_f32(&soft), w, h);
        let (_, f_mixed) = grid(&as_f32(&mixed), w, h);
        let (f_sharp, f_soft, f_mixed) = (f_sharp.unwrap(), f_soft.unwrap(), f_mixed.unwrap());
        assert!(f_soft < f_sharp * 0.35, "{f_soft} {f_sharp}");
        assert!(f_mixed > f_sharp * 0.8, "{f_mixed} {f_sharp}");
    }

    fn series(values: &[(i64, f64)]) -> SharpnessAnalyzer {
        SharpnessAnalyzer {
            samples: values
                .iter()
                .map(|&(frame, f)| Sample { frame, lap: 0.0, lap_half: 0.0, luma: 80.0, focus: Some(f), tiles: [f32::NAN; GRID_W * GRID_H] })
                .collect(),
        }
    }

    /// Passage hors point de 10 s avec des images plus nettes çà et là : un seul défaut, sur
    /// tout le passage (forme des rushes de Manuel).
    #[test]
    fn passage_flou_non_coupe_par_une_image_nette() {
        let v: Vec<(i64, f64)> = (0..1000)
            .step_by(2)
            .map(|f| {
                let soft = (250..500).contains(&f);
                let spike = f % 40 == 0;
                (f, if soft { if spike { 0.2 } else { 0.04 } } else if f % 6 == 0 { 0.15 } else { 0.3 })
            })
            .collect();
        let ctx = TcCtx { base: crate::timecode::TcBase { fps: 25, drop: false }, start: 0, rate: 25.0 };
        let ev = series(&v).focus_events(&[(0, 999)], &ctx, &FocusRules { drop: 0.25, min_s: 3.0, global_min: 0.12 });
        assert_eq!(ev.len(), 1, "{ev:?}");
        assert!(ev[0].start_frame <= 256 && ev[0].end_frame >= 492, "{:?}", (ev[0].start_frame, ev[0].end_frame));
    }

    #[test]
    fn image_sans_texture_non_jugee() {
        let (w, h) = (480, 360);
        let flat = vec![100f32; w * h];
        assert_eq!(grid(&flat, w, h).1, None);
    }

    #[test]
    fn le_flou_baisse_la_mesure() {
        let (sharp, _, _) = measure(&texture(240, 180, 0), 240, 180);
        let (soft, _, _) = measure(&texture(240, 180, 2), 240, 180);
        assert!(soft < sharp * 0.2);
    }

    #[test]
    fn agrandissement_baisse_le_rapport_de_detail() {
        let (w, h) = (240, 180);
        let src = texture(w, h, 0);
        let (l, lh, _) = measure(&src, w, h);
        // Image réduite de moitié puis agrandie au plus proche voisin.
        let mut up = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                up[y * w + x] = src[(y / 2 * 2) * w + x / 2 * 2];
            }
        }
        let (lu, luh, _) = measure(&up, w, h);
        assert!(lu / luh < l / lh);
    }
}
