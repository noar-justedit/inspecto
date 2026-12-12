//! Bords noirs, cadre, letterbox et rotation.
//!
//! Portage du script de Manuel López « QC_borders v2.5 » (Python). Une image sur
//! `SAMPLE_EVERY` est analysée en pleine résolution : épaisseur de noir de chaque côté,
//! transition nette vers l'image, cadre complet, coins noirs en diagonale (rotation).

use crate::event::{Event, Severity, TcCtx};

pub const SAMPLE_EVERY: i64 = 4;
const BLACK: u8 = 2;
const ROW_RATIO: f64 = 0.88;
const COL_RATIO: f64 = 0.76;
const NONBLACK_MIN: f64 = 0.18;
const MAX_EDGE: usize = 50;
const MAX_SINGLE_EDGE: usize = 20;
const CENTER_VETO: f64 = 0.90;
const CENTER_DARK_SINGLE: f64 = 0.35;
const FRAME_MIN_SIDES: usize = 3;
const FRAME_MIN_THICK: usize = 2;
const FRAME_TOL: usize = 18;
const CORNER: usize = 10;
const CORNER_RATIO: f64 = 0.80;
const ROT_MIN: f64 = 0.20;
const ROT_MAX: f64 = 0.80;
const ROT_MAX_THICK: usize = 2;
const ROT_CENTER_MAX: f64 = 0.10;
const BAND: usize = 96;
const MAX_ANALYSIS: usize = 256;
const CENTER_PATCH: usize = 64;
const MERGE_GAP_SAMPLES: i64 = 4;
const MIN_SAMPLES: i64 = 2;

/// Image en niveaux de gris, ligne par ligne.
struct Img {
    w: usize,
    h: usize,
    px: Vec<u8>,
}

impl Img {
    fn at(&self, y: usize, x: usize) -> u8 {
        self.px[y * self.w + x]
    }
    fn row_black(&self, y: usize) -> f64 {
        (0..self.w).filter(|&x| self.at(y, x) <= BLACK).count() as f64 / self.w as f64
    }
    fn col_black(&self, x: usize) -> f64 {
        (0..self.h).filter(|&y| self.at(y, x) <= BLACK).count() as f64 / self.h as f64
    }
    fn block_black(&self, x0: usize, y0: usize, x1: usize, y1: usize) -> f64 {
        if x1 <= x0 || y1 <= y0 {
            return 0.0;
        }
        let mut k = 0;
        for y in y0..y1 {
            for x in x0..x1 {
                if self.at(y, x) <= BLACK {
                    k += 1;
                }
            }
        }
        k as f64 / ((x1 - x0) * (y1 - y0)) as f64
    }
}

/// Extrait une zone et la réduit au plus proche voisin (comme le script d'origine).
#[allow(clippy::too_many_arguments)]
fn crop_nearest(src: &[u8], sw: usize, x0: usize, y0: usize, w: usize, h: usize, nw: usize, nh: usize) -> Img {
    let mut px = Vec::with_capacity(nw * nh);
    for j in 0..nh {
        let sy = y0 + (j * h / nh).min(h - 1);
        for i in 0..nw {
            let sx = x0 + (i * w / nw).min(w - 1);
            px.push(src[sy * sw + sx]);
        }
    }
    Img { w: nw, h: nh, px }
}

fn thickness(ratios: impl Iterator<Item = f64>, min: f64) -> usize {
    ratios.take_while(|&r| r >= min).count()
}

#[derive(Clone, Debug)]
struct Hit {
    start: i64,
    end: i64,
    samples: i64,
    label: String,
    rotation: bool,
    th: [usize; 4], // haut, bas, gauche, droite
}

fn sides(label: &str) -> Vec<&'static str> {
    if label == "FRAME" {
        return vec!["TOP", "BOTTOM", "LEFT", "RIGHT"];
    }
    ["TOP", "BOTTOM", "LEFT", "RIGHT"].into_iter().filter(|s| label.split('+').any(|p| p == *s)).collect()
}

fn analyze_frame(src: &[u8], w: usize, h: usize) -> Option<(String, bool, [usize; 4])> {
    let band = BAND.min(h);
    let lband = BAND.min(w);
    let top = crop_nearest(src, w, 0, 0, w, band, MAX_ANALYSIS.min(w), band);
    let bottom = crop_nearest(src, w, 0, h - band, w, band, MAX_ANALYSIS.min(w), band);
    let left = crop_nearest(src, w, 0, 0, lband, h, lband, MAX_ANALYSIS.min(h));
    let right = crop_nearest(src, w, w - lband, 0, lband, h, lband, MAX_ANALYSIS.min(h));
    let cs = CENTER_PATCH.min(w).min(h);
    let center = crop_nearest(src, w, (w - cs) / 2, (h - cs) / 2, cs, cs, cs, cs);

    let t = thickness((0..top.h).map(|y| top.row_black(y)), ROW_RATIO);
    let b = thickness((0..bottom.h).rev().map(|y| bottom.row_black(y)), ROW_RATIO);
    let l = thickness((0..left.w).map(|x| left.col_black(x)), COL_RATIO);
    let r = thickness((0..right.w).rev().map(|x| right.col_black(x)), COL_RATIO);
    let center_black = center.block_black(0, 0, center.w, center.h);

    // Transition : la première ligne après le noir, et une fenêtre de 3 lignes, contiennent de l'image.
    let tr = |img: &Img, side: usize, th: usize| -> (f64, f64) {
        if th == 0 {
            return (0.0, 0.0);
        }
        let win = 3;
        match side {
            0 if th < img.h => (1.0 - img.row_black(th), 1.0 - img.block_black(0, th, img.w, (th + win).min(img.h))),
            1 if th < img.h => {
                let y = img.h - 1 - th;
                (1.0 - img.row_black(y), 1.0 - img.block_black(0, img.h - th - win.min(img.h - th), img.w, img.h - th))
            }
            2 if th < img.w => (1.0 - img.col_black(th), 1.0 - img.block_black(th, 0, (th + win).min(img.w), img.h)),
            3 if th < img.w => {
                let x = img.w - 1 - th;
                (1.0 - img.col_black(x), 1.0 - img.block_black(img.w - th - win.min(img.w - th), 0, img.w - th, img.h))
            }
            _ => (0.0, 0.0),
        }
    };
    let data = [(t, tr(&top, 0, t)), (b, tr(&bottom, 1, b)), (l, tr(&left, 2, l)), (r, tr(&right, 3, r))];
    let names = ["TOP", "BOTTOM", "LEFT", "RIGHT"];
    let strong: Vec<usize> = (0..4)
        .filter(|&i| {
            let (th, (trn, inner)) = data[i];
            (1..MAX_EDGE).contains(&th) && trn >= NONBLACK_MIN && inner >= NONBLACK_MIN
        })
        .collect();
    let th = [t, b, l, r];

    let frame_sides: Vec<usize> = strong.iter().copied().filter(|&i| th[i] >= FRAME_MIN_THICK).collect();
    if frame_sides.len() >= FRAME_MIN_SIDES {
        let ts: Vec<usize> = frame_sides.iter().map(|&i| th[i]).collect();
        let mut coherent = ts.iter().max().unwrap() - ts.iter().min().unwrap() <= FRAME_TOL;
        if !coherent && frame_sides.len() == 4 {
            coherent = t.abs_diff(b) <= FRAME_TOL && l.abs_diff(r) <= FRAME_TOL;
        }
        if coherent {
            return Some(("FRAME".into(), false, th));
        }
    }
    if !strong.is_empty() {
        let mut allow = true;
        if strong.len() == 1 && (center_black >= CENTER_DARK_SINGLE || th[strong[0]] > MAX_SINGLE_EDGE) {
            allow = false;
        }
        if center_black >= CENTER_VETO && strong.len() < 2 {
            allow = false;
        }
        if allow {
            let mut s: Vec<&str> = strong.iter().map(|&i| names[i]).collect();
            s.sort();
            return Some((s.join("+"), false, th));
        }
    }
    let cb = |img: &Img, x: usize, y: usize| img.block_black(x, y, (x + CORNER).min(img.w), (y + CORNER).min(img.h)) >= CORNER_RATIO;
    let tl = cb(&top, 0, 0);
    let trc = cb(&top, top.w.saturating_sub(CORNER), 0);
    let bl = cb(&bottom, 0, bottom.h.saturating_sub(CORNER));
    let br = cb(&bottom, bottom.w.saturating_sub(CORNER), bottom.h.saturating_sub(CORNER));
    let ratios = [top.row_black(0), bottom.row_black(bottom.h - 1), left.col_black(0), right.col_black(right.w - 1)];
    let all_in = ratios.iter().all(|&x| (ROT_MIN..=ROT_MAX).contains(&x));
    if ((tl && br) || (trc && bl)) && all_in && *th.iter().max().unwrap() <= ROT_MAX_THICK && center_black <= ROT_CENTER_MAX {
        return Some(("ROTATION".into(), true, th));
    }
    None
}

/// Accumule les images échantillonnées pendant le décodage.
#[derive(Default)]
pub struct BorderAnalyzer {
    hits: Vec<Hit>,
}

impl BorderAnalyzer {
    pub fn wants(frame: i64) -> bool {
        frame > 0 && frame % SAMPLE_EVERY == 0
    }

    pub fn push(&mut self, frame: i64, luma: &[u8], w: usize, h: usize) {
        if let Some((label, rotation, th)) = analyze_frame(luma, w, h) {
            self.hits.push(Hit { start: frame, end: frame + SAMPLE_EVERY - 1, samples: 1, label, rotation, th });
        }
    }

    pub fn finish(self, ctx: &TcCtx, total: i64, severity: Severity) -> Vec<Event> {
        let gap = SAMPLE_EVERY * MERGE_GAP_SAMPLES;
        // 1re passe : même étiquette, écart court.
        let mut ev: Vec<Hit> = Vec::new();
        for h in self.hits {
            match ev.last_mut() {
                Some(c) if h.start - c.end <= gap && c.label == h.label => {
                    c.end = h.end;
                    c.samples += 1;
                    for i in 0..4 {
                        c.th[i] = c.th[i].max(h.th[i]);
                    }
                }
                _ => ev.push(h),
            }
        }
        // 2e passe : fusion prudente des événements voisins sur le même axe (plans sombres fragmentés).
        let family = |l: &str| {
            let s = sides(l);
            let v = s.iter().any(|x| *x == "TOP" || *x == "BOTTOM");
            let hz = s.iter().any(|x| *x == "LEFT" || *x == "RIGHT");
            match (l, v, hz) {
                ("FRAME", _, _) => "FRAME",
                ("ROTATION", _, _) => "ROTATION",
                (_, true, false) => "V",
                (_, false, true) => "H",
                _ => "MIXED",
            }
        };
        let axis_th = |h: &Hit| match family(&h.label) {
            "V" => h.th[0].max(h.th[1]),
            "H" => h.th[2].max(h.th[3]),
            _ => 0,
        };
        let mut fused: Vec<Hit> = Vec::new();
        for h in ev {
            if let Some(c) = fused.last_mut() {
                let fa = family(&c.label);
                if h.start - c.end <= gap && fa == family(&h.label) && (fa == "V" || fa == "H") {
                    let (ta, tb) = (axis_th(c), axis_th(&h));
                    let tol = 2.max(((ta.max(tb)) as f64 * 0.5).round() as usize);
                    if ta.abs_diff(tb) <= tol {
                        let mut s = sides(&c.label);
                        s.extend(sides(&h.label));
                        s.sort();
                        s.dedup();
                        c.label = s.join("+");
                        c.end = h.end;
                        c.samples += h.samples;
                        for i in 0..4 {
                            c.th[i] = c.th[i].max(h.th[i]);
                        }
                        continue;
                    }
                }
            }
            fused.push(h);
        }
        fused
            .into_iter()
            .filter(|h| h.samples >= MIN_SAMPLES)
            .map(|h| {
                // Fin prudente : un échantillon plus tôt, pour ne pas déborder sur le plan suivant.
                let end = (h.end - SAMPLE_EVERY).max(h.start).min(total - 1);
                let label = if h.rotation {
                    "Corners cut (rotated picture?)".to_string()
                } else if h.label == "FRAME" {
                    "Black frame around the picture (scaling?)".to_string()
                } else {
                    let s = sides(&h.label).iter().map(|x| x.to_lowercase()).collect::<Vec<_>>().join(" + ");
                    format!("Black border: {s}")
                };
                let mut e = ctx.event(
                    "borders",
                    severity,
                    h.start,
                    end,
                    label,
                    format!("thickness px top {} bottom {} left {} right {}", h.th[0], h.th[1], h.th[2], h.th[3]),
                );
                e.area = Some(h.th.map(|t| t as u32));
                e
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: usize, h: usize, border_left: usize) -> Vec<u8> {
        let mut v = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                v[y * w + x] = if x < border_left { 0 } else { 60 + ((x * 7 + y * 13) % 120) as u8 };
            }
        }
        v
    }

    #[test]
    fn bord_gauche_10px() {
        let img = image(640, 360, 10);
        let r = analyze_frame(&img, 640, 360).unwrap();
        assert_eq!(r.0, "LEFT");
        assert!(r.2[2] >= 3); // réduite à 256 de large : ~4 px
    }

    #[test]
    fn image_pleine_sans_bord() {
        assert!(analyze_frame(&image(640, 360, 0), 640, 360).is_none());
    }
}
