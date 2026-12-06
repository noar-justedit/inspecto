//! Visage flou alors qu'une autre zone de l'image est nette (idée de Manuel López). Expérimental.
//!
//! Une image par seconde, réduite à 960 px de large au plus, passe dans un détecteur de visages de
//! face (SeetaFace, port Rust `rustface`, modèle embarqué). Pour chaque visage assez grand, on
//! mesure la netteté de la bande des yeux et on la compare à la meilleure zone de la même image
//! (`sharpness::grid`). Une alerte seulement si le visage reste nettement plus mou pendant au
//! moins `faces.min_s` secondes : le point est probablement sur le fond.

use crate::event::{Event, Severity, TcCtx};
use crate::sharpness;

static MODEL: &[u8] = include_bytes!("../../../assets/models/seeta_fd_frontal_v1.0.bin");

/// Largeur maximale de l'image donnée au détecteur.
pub const MAX_W: usize = 960;
/// Hauteur minimale d'un visage jugé, en part de la hauteur de l'image.
const MIN_FACE: f64 = 0.08;

#[derive(Clone, Debug)]
pub struct FaceSample {
    pub frame: i64,
    /// Netteté de la meilleure zone de l'image.
    pub best: Option<f64>,
    /// Netteté de la bande des yeux de chaque visage jugé (None : pas assez de texture).
    pub faces: Vec<Option<f64>>,
}

pub struct FaceAnalyzer {
    detector: Box<dyn rustface::Detector>,
    pub samples: Vec<FaceSample>,
}

impl FaceAnalyzer {
    pub fn new() -> FaceAnalyzer {
        let model = rustface::read_model(MODEL).expect("modèle de visages embarqué");
        let mut detector = rustface::create_detector_with_model(model);
        detector.set_min_face_size(40);
        detector.set_score_thresh(4.0);
        detector.set_pyramid_scale_factor(0.8);
        detector.set_slide_window_step(4, 4);
        FaceAnalyzer { detector, samples: Vec::new() }
    }

    /// Facteur de réduction pour qu'une image de largeur `w` tienne dans MAX_W.
    pub fn factor(w: usize) -> usize {
        w.div_ceil(MAX_W).max(1)
    }

    /// Image de luminance réduite d'un facteur entier (moyenne par bloc).
    pub fn reduce(luma: &[u8], w: usize, h: usize, k: usize) -> (Vec<u8>, usize, usize) {
        let (sw, sh) = (w / k, h / k);
        let mut out = vec![0u8; sw * sh];
        let n = (k * k) as u32;
        for y in 0..sh {
            for x in 0..sw {
                let mut s = 0u32;
                for dy in 0..k {
                    let row = (y * k + dy) * w + x * k;
                    for dx in 0..k {
                        s += luma[row + dx] as u32;
                    }
                }
                out[y * sw + x] = (s / n) as u8;
            }
        }
        (out, sw, sh)
    }

    pub fn push(&mut self, frame: i64, img: &[u8], w: usize, h: usize) {
        if w < 64 || h < 64 {
            return;
        }
        let found = self.detector.detect(&rustface::ImageData::new(img, w as u32, h as u32));
        let px: Vec<f32> = img.iter().map(|&v| v as f32).collect();
        let (_, best) = sharpness::grid(&px, w, h);
        let mut faces = Vec::new();
        for f in found {
            let b = f.bbox();
            let (bx, by, bw, bh) = (b.x() as i64, b.y() as i64, b.width() as i64, b.height() as i64);
            if (bh as f64) < MIN_FACE * h as f64 {
                continue;
            }
            // Bande des yeux : de 20 % à 55 % de la hauteur du cadre du visage, ramenée à l'image
            // (un visage coupé par le bord garde sa bande des yeux à la bonne place).
            let (x0, x1) = (bx.max(0), (bx + bw).min(w as i64));
            let (y0, y1) = ((by + bh / 5).max(0), (by + bh * 11 / 20).min(h as i64));
            if x1 - x0 < bw / 2 || y1 - y0 < 4 {
                continue;
            }
            faces.push(sharpness::region_focus(&px, w, x0 as usize, y0 as usize, (x1 - x0) as usize, (y1 - y0) as usize));
        }
        self.samples.push(FaceSample { frame, best, faces });
    }

}

/// Visages nettement plus mous que la meilleure zone de l'image, pendant au moins `min_s`
/// secondes dans un même plan. `ratio` : part de la meilleure zone sous laquelle un visage est mou.
/// `every` : écart entre deux images mesurées.
pub fn events(samples: &[FaceSample], shots: &[(i64, i64)], ctx: &TcCtx, every: i64, ratio: f64, min_s: f64) -> Vec<Event> {
    {
        let soft = |s: &FaceSample| match s.best {
            Some(b) => s.faces.iter().flatten().any(|f| *f < ratio * b) && !s.faces.iter().flatten().any(|f| *f >= ratio * b),
            None => false,
        };
        let min_len = (min_s * ctx.rate).round() as i64;
        let mut ev = Vec::new();
        for &(a, b) in shots {
            let ss: Vec<&FaceSample> = samples.iter().filter(|s| s.frame >= a && s.frame <= b).collect();
            let mut i = 0;
            while i < ss.len() {
                if !soft(ss[i]) {
                    i += 1;
                    continue;
                }
                let mut j = i;
                while j + 1 < ss.len() && soft(ss[j + 1]) && ss[j + 1].frame - ss[j].frame <= every {
                    j += 1;
                }
                let (x, y) = (ss[i].frame, (ss[j].frame + every - 1).min(b));
                if y - x + 1 >= min_len {
                    let worst = ss[i..=j]
                        .iter()
                        .filter_map(|s| Some(s.faces.iter().flatten().cloned().fold(f64::MAX, f64::min) / s.best?))
                        .fold(f64::MAX, f64::min);
                    ev.push(
                        ctx.event(
                            "faces",
                            Severity::Warning,
                            x,
                            y,
                            "Soft face, another area is sharp",
                            format!("eyes at {:.0} % of the sharpest area, for {:.1} s (focus on the background?)", worst * 100.0, (y - x + 1) as f64 / ctx.rate),
                        )
                        .experimental(),
                    );
                }
                i = j + 1;
            }
        }
        ev
    }
}

impl Default for FaceAnalyzer {
    fn default() -> Self {
        FaceAnalyzer::new()
    }
}
