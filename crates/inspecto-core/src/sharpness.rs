//! Netteté (perte de mise au point) et détection d'image agrandie (upscale). Expérimental.
//!
//! Mesure : variance du Laplacien sur le centre de l'image (2/3 de la largeur et de la hauteur),
//! à pleine résolution et sur une version réduite de moitié. Une image nette a beaucoup de détail
//! fin ; une image agrandie n'a presque pas de détail plus fin que sa définition d'origine, donc
//! un rapport « pleine / demi » anormalement bas.
//!
//! Un seuil absolu ne marche pas d'un plan à l'autre (texture, décor). On compare donc :
//! - dans un plan : chute durable par rapport aux meilleures images du même plan ;
//! - entre fichiers : prises d'un même plan (voir `report::compare_takes`).

use crate::event::{runs, Event, Severity, TcCtx};

pub const SAMPLE_EVERY: i64 = 2;

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub frame: i64,
    pub lap: f64,
    pub lap_half: f64,
    pub luma: f64,
}

fn lap_var(px: &[f32], w: usize, h: usize) -> f64 {
    if w < 3 || h < 3 {
        return 0.0;
    }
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

#[derive(Default)]
pub struct SharpnessAnalyzer {
    pub samples: Vec<Sample>,
}

impl SharpnessAnalyzer {
    pub fn wants(frame: i64) -> bool {
        frame % SAMPLE_EVERY == 0
    }

    pub fn push(&mut self, frame: i64, luma: &[u8], w: usize, h: usize) {
        let (lap, lap_half, y) = measure(luma, w, h);
        self.samples.push(Sample { frame, lap, lap_half, luma: y });
    }

    /// Netteté médiane du fichier (images éclairées), pour comparer les prises.
    pub fn score(&self) -> Option<f64> {
        let mut v: Vec<f64> = self.samples.iter().filter(|s| s.luma > 25.0).map(|s| s.lap).collect();
        if v.len() < 5 {
            return None;
        }
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        Some(v[v.len() / 2])
    }

    /// Rapport médian entre le détail fin (pleine résolution) et le détail moyen (demi-résolution).
    pub fn detail_ratio(&self) -> Option<f64> {
        let mut v: Vec<f64> = self.samples.iter().filter(|s| s.luma > 25.0 && s.lap_half > 1.0).map(|s| s.lap / s.lap_half).collect();
        if v.len() < 5 {
            return None;
        }
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        Some(v[v.len() / 2])
    }

    /// Chutes de netteté durables dans un plan (au moins 1 s sous 45 % des meilleures images du plan).
    /// `drop` : part de la netteté des meilleures images du plan sous laquelle une image est molle (0,45).
    pub fn focus_drops(&self, shots: &[(i64, i64)], ctx: &TcCtx, drop: f64) -> Vec<Event> {
        let mut ev = Vec::new();
        let min_len = ctx.rate.round() as i64;
        for &(a, b) in shots {
            if b - a + 1 < 2 * min_len {
                continue;
            }
            let all: Vec<&Sample> = self.samples.iter().filter(|s| s.frame >= a && s.frame <= b && s.luma > 25.0).collect();
            if all.len() < 8 {
                continue;
            }
            // Les fondus font chuter la netteté avec la lumière : on écarte les images nettement
            // plus sombres que le plan.
            let mut lum: Vec<f64> = all.iter().map(|s| s.luma).collect();
            lum.sort_by(|x, y| x.partial_cmp(y).unwrap());
            let lum_med = lum[lum.len() / 2];
            let ss: Vec<&Sample> = all.into_iter().filter(|s| s.luma >= 0.75 * lum_med).collect();
            if ss.len() < 8 {
                continue;
            }
            let mut v: Vec<f64> = ss.iter().map(|s| s.lap).collect();
            v.sort_by(|x, y| x.partial_cmp(y).unwrap());
            let reference = v[(v.len() * 9 / 10).min(v.len() - 1)];
            if reference < 5.0 {
                continue;
            }
            let low: Vec<i64> = ss.iter().filter(|s| s.lap < drop * reference).map(|s| s.frame).collect();
            for (x, y) in runs(&low, SAMPLE_EVERY) {
                if y - x + 1 >= min_len {
                    let worst = ss.iter().filter(|s| s.frame >= x && s.frame <= y).map(|s| s.lap).fold(f64::MAX, f64::min);
                    ev.push(
                        ctx.event(
                            "sharpness",
                            Severity::Warning,
                            x,
                            y,
                            "Loss of sharpness within the shot",
                            format!("sharpness down to {:.0} % of the shot's best frames (focus pull or soft focus?)", worst / reference * 100.0),
                        )
                        .experimental(),
                    );
                }
            }
        }
        ev
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
