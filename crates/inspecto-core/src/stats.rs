//! Mesures d'image : niveaux (luminance, saturation, hors plage, lignes répétées), zone non
//! noire, gamut RVB et écrans d'avertissement, calculés par inspecto sur l'image YUV décodée une
//! seule fois (`frames::for_each_frame`) ; entrelacement par le filtre `idet` de FFmpeg (lecture à
//! part, seulement si le contrôle est demandé).
//!
//! Seulement des filtres LGPL : le FFmpeg livré avec inspecto est compilé sans `--enable-gpl`.
//!
//! - Niveaux (`frame_levels`) : mêmes valeurs, image par image, que le filtre `signalstats` de
//!   FFmpeg 8.1 (vérifié par un test), sans son calcul de teinte inutile ici.
//! - Zone non noire : lignes et colonnes dont la luminance moyenne dépasse `ACTIVE_LIMIT`.
//! - Gamut (EBU R103 : -5 % / 105 %) et écrans d'avertissement : sur une copie réduite au quart
//!   (moyennes de surface) en YUV 4:4:4 16 bits, convertie en RVB.

use crate::control::Control;
use crate::event::{runs, Event, Severity, TcCtx};
use crate::probe::VideoStream;
use crate::profile::Profile;
use crate::tools::Tools;
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;

/// Libellés des défauts de niveaux (le lecteur les reconnaît pour afficher le zébra).
pub const CRUSHED_BLACKS: &str = "Crushed blacks";
pub const CLIPPED_HIGHLIGHTS: &str = "Clipped highlights";

/// Noir et blanc de la source, en valeurs 8 bits : 16 et 235 en plage vidéo, 0 et 255 en plage
/// pleine (source RVB : ramenée en plage vidéo pour la mesure, voir `measure_format`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BlackWhite {
    pub black: f64,
    pub white: f64,
}

impl BlackWhite {
    pub fn of(v: &VideoStream) -> BlackWhite {
        if measure_format(v).full_range { BlackWhite { black: 0.0, white: 255.0 } } else { BlackWhite { black: 16.0, white: 235.0 } }
    }

    /// Luminance (8 bits) au noir : au plus 1 niveau au-dessus (noirs bouchés).
    pub fn at_black(&self, y: f64) -> bool {
        y <= self.black + 1.0
    }

    /// Luminance (8 bits) au blanc : au plus 1 niveau au-dessous (blancs brûlés).
    pub fn at_white(&self, y: f64) -> bool {
        y >= self.white - 1.0
    }
}

#[derive(Clone, Debug, Default)]
pub struct FrameStats {
    pub ymin: f64,
    pub ylow: f64,
    pub yavg: f64,
    pub yhigh: f64,
    pub ymax: f64,
    pub satavg: f64,
    pub sathigh: f64,
    pub satmax: f64,
    pub brng: f64,
    pub vrep: f64,
    /// Zone non noire (x1, x2, y1, y2) : premières et dernières lignes et colonnes dont la
    /// luminance moyenne dépasse `ACTIVE_LIMIT` (même règle que le filtre cropdetect).
    pub crop: Option<(i64, i64, i64, i64)>,
    /// 't' tff, 'b' bff, 'p' progressif, 'u' indéterminé.
    pub field: char,
    pub gamut_over: f64,
    pub gamut_under: f64,
    /// Bandeau de couleur sur toute la largeur au milieu de l'image (message d'analyse de Premiere
    /// resté dans l'export) : première et dernière ligne sur l'image réduite au quart, hauteur de
    /// cette image, teinte en degrés.
    pub banner: Option<(u16, u16, u16, f32)>,
    /// Image presque entièrement d'une seule teinte saturée (écran « Media Offline ») : part des
    /// pixels de cette teinte, teinte en degrés.
    pub screen: Option<(f32, f32)>,
    /// Image identique à la précédente (image réduite au quart, écart moyen < 0,2 %).
    pub still: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct StatsSummary {
    /// Valeurs ramenées à l'échelle 8 bits.
    pub y_min: f64,
    pub y_max: f64,
    pub y_avg: f64,
    pub sat_max: f64,
    pub brng_max_percent: f64,
    pub gamut_over_max_percent: f64,
    pub gamut_under_max_percent: f64,
    pub fields_tff: u64,
    pub fields_bff: u64,
    pub fields_progressive: u64,
    pub active_area: Option<String>,
    /// Hauteur utile la plus fréquente, en lignes.
    pub active_height: Option<i64>,
}

fn kr_kb(color_space: &str, height: u32) -> (f64, f64) {
    match color_space {
        "bt2020nc" | "bt2020c" | "bt2020" => (0.2627, 0.0593),
        "bt470bg" | "smpte170m" | "bt601" => (0.299, 0.114),
        "bt709" => (0.2126, 0.0722),
        // Sans indication : la définition standard est en BT.601, le reste en BT.709.
        _ if height <= 576 => (0.299, 0.114),
        _ => (0.2126, 0.0722),
    }
}

/// Format dans lequel les mesures sont faites. Les sources YUV sont mesurées telles quelles ;
/// les autres (RVB, niveaux de gris…) sont d'abord converties en YUV 10 bits BT.709 plage
/// vidéo, pour que l'échelle et la matrice soient connues au lieu d'être devinées.
#[derive(Clone, Debug, PartialEq)]
pub struct MeasureFormat {
    /// Filtres placés avant les mesures (vide pour une source YUV).
    pub convert: &'static str,
    pub depth: u32,
    pub full_range: bool,
    pub kr: f64,
    pub kb: f64,
}

/// Seuil de la zone non noire, en part de la valeur maximale : 0,094 × 255 = 24 en 8 bits.
pub const ACTIVE_LIMIT: f64 = 0.094;

pub fn measure_format(v: &VideoStream) -> MeasureFormat {
    if v.pix_fmt.starts_with("yuv") {
        let (kr, kb) = kr_kb(&v.color_space, v.height);
        MeasureFormat {
            convert: "",
            depth: crate::probe::bit_depth_from_pix_fmt(&v.pix_fmt).unwrap_or(8).clamp(8, 16),
            full_range: v.color_range == "pc" || v.pix_fmt.starts_with("yuvj"),
            kr,
            kb,
        }
    } else {
        MeasureFormat { convert: "scale=out_color_matrix=bt709:out_range=tv,format=yuv444p10le,", depth: 10, full_range: false, kr: 0.2126, kb: 0.0722 }
    }
}

/// Image YUV 4:4:4 16 bits (copie au quart) lue en RVB normalisé (0 à 1, hors gamut possible),
/// selon la plage et la matrice de la source.
struct Rgb444<'a> {
    buf: &'a [u8],
    n: usize,
    full_range: bool,
    kr: f64,
    kb: f64,
}

impl Rgb444<'_> {
    fn rgb(&self, i: usize) -> (f64, f64, f64) {
        let rd = |plane: usize| {
            let o = (plane * self.n + i) * 2;
            u16::from_le_bytes([self.buf[o], self.buf[o + 1]]) as f64 / 65535.0
        };
        let (y, u, v) = (rd(0), rd(1), rd(2));
        let (yy, cb, cr) = if self.full_range { (y, u - 0.5, v - 0.5) } else { ((y * 255.0 - 16.0) / 219.0, (u * 255.0 - 128.0) / 224.0, (v * 255.0 - 128.0) / 224.0) };
        let (kr, kb) = (self.kr, self.kb);
        let r = yy + 2.0 * (1.0 - kr) * cr;
        let b = yy + 2.0 * (1.0 - kb) * cb;
        let g = (yy - kr * r - kb * b) / (1.0 - kr - kb);
        (r, g, b)
    }
}

/// Pixel assez saturé pour compter dans un bandeau (`banner`), d'après son maximum et son
/// minimum RVB.
fn banner_saturated(mx: f64, mn: f64) -> bool {
    mx >= 0.35 && mx - mn >= 0.35
}

/// Pixel assez saturé pour compter dans un écran uni (`screen`).
fn screen_saturated(mx: f64, mn: f64) -> bool {
    mx >= 0.12 && (mx - mn) >= 0.5 * mx
}

/// Teinte TSV en degrés (0 à 360) d'un pixel RVB de maximum `mx` et d'écart `d` > 0.
fn hue_deg(r: f64, g: f64, b: f64, mx: f64, d: f64) -> f64 {
    if mx == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if mx == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    }
}

/// Pixel de l'image au quart en RVB normalisé, et sa teinte TSV en degrés s'il est assez saturé
/// pour le bandeau ou l'écran (sinon NaN).
#[derive(Clone, Copy, Default)]
struct Px {
    r: f64,
    g: f64,
    b: f64,
    hue: f64,
}

/// Convertit l'image au quart en RVB, avec la teinte des pixels saturés : une seule fois pour le
/// gamut, le bandeau et l'écran.
fn to_rgb(img: &Rgb444, out: &mut Vec<Px>) {
    use rayon::prelude::*;
    out.resize(img.n, Px::default());
    out.par_chunks_mut(PIXELS_PER_TASK).enumerate().for_each(|(k, chunk)| {
        for (j, o) in chunk.iter_mut().enumerate() {
            let (r, g, b) = img.rgb(k * PIXELS_PER_TASK + j);
            let mut hue = f64::NAN;
            let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
            // Teinte de tous les pixels que `banner` ou `screen` liront.
            if banner_saturated(mx, mn) || screen_saturated(mx, mn) {
                hue = hue_deg(r, g, b, mx, mx - mn);
            }
            *o = Px { r, g, b, hue };
        }
    });
}

/// Part des pixels hors gamut par excès et par défaut, sur `n` pixels lus en RVB par `rgb` :
/// depuis la conversion déjà faite (`to_rgb`, avertissements cochés), sinon directement depuis
/// l'image au quart, sans tampon intermédiaire.
fn gamut(n: usize, rgb: impl Fn(usize) -> (f64, f64, f64) + Sync) -> (f64, f64) {
    use rayon::prelude::*;
    // Comptes entiers par tranche de pixels, additionnés : exact quel que soit le découpage.
    let (over, under) = (0..n)
        .into_par_iter()
        .with_min_len(PIXELS_PER_TASK)
        .map(|i| {
            let (r, g, b) = rgb(i);
            let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
            ((mx > 1.05) as usize, (mn < -0.05) as usize)
        })
        .reduce(|| (0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    (over as f64 / n as f64, under as f64 / n as f64)
}

/// Taille minimale d'une tâche de calcul par pixel sur l'image au quart (en dessous, la
/// répartition coûte plus que le calcul).
const PIXELS_PER_TASK: usize = 16_384;

/// Bandeau d'avertissement incrusté par un logiciel de montage (Premiere Pro : Warp Stabilizer
/// « Click Analyze to begin. », « Analyzing in background », Morph Cut) : une bande de couleur
/// saturée et d'une seule teinte, sur toute la largeur, haute de 3 à 10 % de l'image, centrée
/// entre 40 et 60 % de la hauteur, sur tout un plan (filtré dans `analyze.rs`). Mesuré sur un export UHD de Noar (Premiere, 8 déc. 2026) : bleu
/// RVB ≈ (25, 70, 220), lignes 991 à 1120 sur 2160 (46 à 52 %), légèrement transparent (l'image
/// passe un peu au travers), texte blanc au centre sur 11 % de la largeur.
fn banner(px: &[Px], w: usize, h: usize) -> Option<(u16, u16, u16, f32)> {
    // Lignes mesurées : le milieu de l'image (bandeau entre 25 et 75 %) et une marge au-dessus et
    // au-dessous pour vérifier que la bande se détache de l'image.
    let (lo, hi) = (h * 25 / 100, h * 75 / 100);
    // Par ligne : part de pixels saturés, et teinte moyenne (vecteur unitaire) de ces pixels.
    let mut ok = vec![false; h];
    // Somme des vecteurs de teinte des pixels saturés de chaque ligne.
    let mut vec_sum = vec![(0.0f64, 0.0f64); h];
    let mut hue = vec![0.0f64; h];
    // Lignes indépendantes : calculées en parallèle, chacune dans le même ordre qu'en un seul fil.
    let measured: Vec<(usize, f64, f64)> = {
        use rayon::prelude::*;
        (h * 10 / 100..h * 90 / 100)
            .into_par_iter()
            .map(|y| {
                let (mut sat, mut cx, mut cy) = (0usize, 0.0f64, 0.0f64);
                for p in &px[y * w..(y + 1) * w] {
                    let (mx, mn) = (p.r.max(p.g).max(p.b), p.r.min(p.g).min(p.b));
                    if banner_saturated(mx, mn) {
                        sat += 1;
                        let a = p.hue.to_radians();
                        cx += a.cos();
                        cy += a.sin();
                    }
                }
                (sat, cx, cy)
            })
            .collect()
    };
    for (y, (sat, cx, cy)) in (h * 10 / 100..).zip(measured) {
        vec_sum[y] = (cx, cy);
        if sat as f64 >= 0.8 * w as f64 && (cx * cx + cy * cy).sqrt() >= 0.9 * sat as f64 {
            ok[y] = true;
            hue[y] = cy.atan2(cx).to_degrees().rem_euclid(360.0);
        }
    }
    let mut y = lo;
    while y < hi {
        if !ok[y] {
            y += 1;
            continue;
        }
        let a = y;
        while y < hi && ok[y] && (hue[y] - hue[a]).abs().min(360.0 - (hue[y] - hue[a]).abs()) <= 20.0 {
            y += 1;
        }
        let (len, mid) = (y - a, (a + y) as f64 / 2.0 / h as f64);
        // La bande se détache : au-dessus et au-dessous, sur sa hauteur, moins de la moitié de
        // l'image a sa teinte (un écran uni entier, Media Offline par exemple, n'est pas un bandeau).
        let (hc, hs) = (hue[a].to_radians().cos(), hue[a].to_radians().sin());
        let around = |r: std::ops::Range<usize>| r.clone().map(|i| (vec_sum[i].0 * hc + vec_sum[i].1 * hs) / w as f64).sum::<f64>() / r.len().max(1) as f64;
        let clear = around(a.saturating_sub(len)..a) < 0.5 && around(y..(y + len).min(h)) < 0.5;
        if clear && len * 100 >= h * 3 && len * 100 <= h * 10 && (0.40..=0.60).contains(&mid) {
            return Some((a as u16, (y - 1) as u16, h as u16, hue[a] as f32));
        }
    }
    None
}


/// Écran généré par un logiciel de montage à la place d'un média manquant (Premiere Pro : fond
/// rouge en dégradé vertical, texte « Media offline » en plusieurs langues ; Resolve : fond
/// bordeaux, triangle et texte rouges) : au moins 70 % des pixels ont la même teinte saturée
/// (saturation TSV ≥ 0,5, valeur ≥ 0,12, à 15° près). Mesuré sur un export UHD de Noar (Premiere,
/// 8 déc. 2026) : rouge RVB (226, 74, 76) en haut à (100, 34, 41) en bas, image fixe. Un écran
/// gris neutre (Media Composer) n'est pas couvert.
fn screen(px: &[Px]) -> Option<(f32, f32)> {
    use rayon::prelude::*;
    let n = px.len();
    // Histogramme entier par tranche de pixels, additionné : exact quel que soit le découpage.
    let bins = px
        .par_iter()
        .with_min_len(PIXELS_PER_TASK)
        .fold(
            || [0usize; 72],
            |mut bins, p| {
                let (mx, mn) = (p.r.max(p.g).max(p.b), p.r.min(p.g).min(p.b));
                if screen_saturated(mx, mn) {
                    bins[((p.hue / 5.0) as usize).min(71)] += 1;
                }
                bins
            },
        )
        .reduce(
            || [0usize; 72],
            |mut a, b| {
                a.iter_mut().zip(b).for_each(|(x, y)| *x += y);
                a
            },
        );
    // Teinte dominante : la fenêtre de 30° (6 cases de 5°) la plus remplie, en boucle.
    let (best, count) = (0..72).map(|k| (k, (0..6).map(|j| bins[(k + j) % 72]).sum::<usize>())).max_by_key(|x| x.1)?;
    let frac = count as f64 / n.max(1) as f64;
    (frac >= 0.7).then(|| (frac as f32, ((best as f32 * 5.0 + 15.0) % 360.0)))
}

/// Temps de calcul des mesures de l'image, en secondes. Les niveaux tournent en même temps que
/// le reste, qui s'enchaîne : zone non noire, copie au quart, couleur.
#[derive(Clone, Copy, Default)]
pub struct MeasureTimes {
    pub levels: f64,
    /// Zone non noire.
    pub active: f64,
    /// Copie au quart.
    pub quarter: f64,
    /// Gamut, bandeau et écran (conversion en RVB comprise).
    pub colour: f64,
}

/// Mesures image par image, à partir des images décodées une seule fois.
pub struct Measurer {
    mf: MeasureFormat,
    screens: bool,
    frames: Vec<FrameStats>,
    /// Copie au quart en YUV 4:4:4 16 bits (octets petit-boutistes, trois plans à la suite).
    quarter: Vec<u8>,
    /// Poids de la copie au quart.
    weights: QuarterWeights,
    /// La même en RVB (`to_rgb`).
    rgb: Vec<Px>,
    prev_y: Vec<u8>,
    w4: usize,
    h4: usize,
    /// Temps de calcul, en secondes.
    pub work: MeasureTimes,
    /// Profondeur de l'image décodée, si elle diffère de celle annoncée par ffprobe (qui sert à
    /// ramener les mesures en valeurs 8 bits dans `detect`).
    depth_mismatch: Option<u32>,
}

impl Measurer {
    pub fn new(v: &VideoStream, screens: bool) -> Measurer {
        let (w4, h4) = (((v.width / 4).max(2) & !1) as usize, ((v.height / 4).max(2) & !1) as usize);
        Measurer { mf: measure_format(v), screens, frames: Vec::new(), quarter: Vec::new(), weights: QuarterWeights::default(), rgb: Vec::new(), prev_y: Vec::new(), w4, h4, work: MeasureTimes::default(), depth_mismatch: None }
    }

    pub fn push(&mut self, pic: &crate::frames::Picture) {
        let p = &pic.planar;
        if p.depth != self.mf.depth {
            self.depth_mismatch = Some(p.depth);
        }
        // Deux calculs indépendants en même temps : les niveaux, et le reste (zone active, copie
        // au quart, gamut, bandeaux et écrans).
        let (w4, h4, screens) = (self.w4, self.h4, self.screens);
        let (mf, quarter, weights, rgb, prev_y) = (&self.mf, &mut self.quarter, &mut self.weights, &mut self.rgb, &mut self.prev_y);
        let ((l, t_levels), (crop, g, warnings, t_rest)) = rayon::join(
            || {
                let t = std::time::Instant::now();
                (frame_levels(pic.yuv, p), t.elapsed().as_secs_f64())
            },
            || {
                let t0 = std::time::Instant::now();
                let crop = active_area(pic.yuv, p, active_min_val(p.depth));
                let t1 = std::time::Instant::now();
                quarter_444(pic.yuv, p, w4, h4, quarter, weights);
                let t2 = std::time::Instant::now();
                let n = w4 * h4;
                let buf = &quarter[..];
                let img = Rgb444 { buf, n, full_range: mf.full_range, kr: mf.kr, kb: mf.kb };
                // La conversion en RVB n'est gardée que pour les avertissements, qui la relisent.
                let g = if screens {
                    to_rgb(&img, rgb);
                    gamut(n, |i| (rgb[i].r, rgb[i].g, rgb[i].b))
                } else {
                    gamut(n, |i| img.rgb(i))
                };
                let warnings = screens.then(|| {
                    let y = &buf[..n * 2];
                    let still = prev_y.len() == y.len() && {
                        let d: u64 = y.chunks_exact(2).zip(prev_y.chunks_exact(2)).map(|(a, b)| (u16::from_le_bytes([a[0], a[1]]) as i64 - u16::from_le_bytes([b[0], b[1]]) as i64).unsigned_abs()).sum();
                        (d as f64 / n as f64) < 0.002 * 65535.0
                    };
                    prev_y.clear();
                    prev_y.extend_from_slice(y);
                    (banner(rgb, w4, h4), screen(rgb), still)
                });
                let t3 = std::time::Instant::now();
                (crop, g, warnings, [(t1 - t0).as_secs_f64(), (t2 - t1).as_secs_f64(), (t3 - t2).as_secs_f64()])
            },
        );
        self.work.levels += t_levels;
        self.work.active += t_rest[0];
        self.work.quarter += t_rest[1];
        self.work.colour += t_rest[2];
        let mut f = FrameStats {
            ymin: l.ymin,
            ylow: l.ylow,
            yavg: l.yavg,
            yhigh: l.yhigh,
            ymax: l.ymax,
            satavg: l.satavg,
            sathigh: l.sathigh,
            satmax: l.satmax,
            brng: l.brng,
            vrep: l.vrep,
            crop,
            field: 'u',
            gamut_over: g.0,
            gamut_under: g.1,
            ..Default::default()
        };
        if let Some(w) = warnings {
            (f.banner, f.screen, f.still) = w;
        }
        self.frames.push(f);
    }

    /// Mesures de toutes les images, avec l'entrelacement lu par `fields` s'il a été mesuré.
    pub fn finish(mut self, fields: Option<Vec<char>>) -> anyhow::Result<Vec<FrameStats>> {
        if let Some(d) = self.depth_mismatch {
            anyhow::bail!("picture decoded in {d} bits, {} bits announced: levels would be misread", self.mf.depth);
        }
        for (f, c) in self.frames.iter_mut().zip(fields.unwrap_or_default()) {
            f.field = c;
        }
        Ok(self.frames)
    }
}

/// Première et dernière colonne (x1, x2) et ligne (y1, y2) dont la luminance moyenne dépasse
/// `lim` ; None si l'image est entièrement noire. Sommes entières exactes, en bandes de lignes.
fn active_area(yuv: &[u8], p: &Planar, lim: i64) -> Option<(i64, i64, i64, i64)> {
    let (w, h) = (p.w, p.h);
    let band = |y0: usize, y1: usize| {
        let (mut rows, mut cols) = (Vec::with_capacity(y1 - y0), vec![0u64; w]);
        let mut line = vec![0u32; w];
        for y in y0..y1 {
            read_row(yuv, p, y * w, &mut line);
            let mut sum = 0u64;
            for (c, &v) in cols.iter_mut().zip(&line) {
                *c += v as u64;
                sum += v as u64;
            }
            rows.push(sum);
        }
        (rows, cols)
    };
    use rayon::prelude::*;
    let (threads, per) = crate::frames::bands(w * h, crate::frames::PARALLEL_MIN, h);
    let parts: Vec<(Vec<u64>, Vec<u64>)> = (0..threads).into_par_iter().map(|k| band((k * per).min(h), ((k + 1) * per).min(h))).collect();
    let mut rows = Vec::with_capacity(h);
    let mut cols = vec![0u64; w];
    for (r, c) in parts {
        rows.extend(r);
        for (a, b) in cols.iter_mut().zip(c) {
            *a += b;
        }
    }
    let lim = lim.max(0) as u64;
    let span = |v: &[u64], n: u64| {
        let first = v.iter().position(|&s| s > lim * n)?;
        let last = v.iter().rposition(|&s| s > lim * n)?;
        Some((first as i64, last as i64))
    };
    let (x1, x2) = span(&cols, h as u64)?;
    let (y1, y2) = span(&rows, w as u64)?;
    Some((x1, x2, y1, y2))
}

/// Échantillons `start..start + out.len()` de l'image (octets, ou 16 bits petit-boutistes).
fn read_row(yuv: &[u8], p: &Planar, start: usize, out: &mut [u32]) {
    let n = out.len();
    if p.depth > 8 {
        for (o, b) in out.iter_mut().zip(yuv[2 * start..2 * (start + n)].chunks_exact(2)) {
            *o = u16::from_le_bytes([b[0], b[1]]) as u32;
        }
    } else {
        for (o, &b) in out.iter_mut().zip(&yuv[start..start + n]) {
            *o = b as u32;
        }
    }
}

/// Copie au quart en YUV 4:4:4 16 bits : moyenne de surface de chaque plan (la chroma
/// sous-échantillonnée est moyennée sur la même surface d'image), valeur × 2^(16 - bits) comme
/// la conversion de swscale vers 16 bits.
/// Poids de la copie au quart pour chaque plan (colonnes, lignes), calculés une fois par taille
/// de plans (`area_weights`).
#[derive(Default)]
struct QuarterWeights {
    size: (usize, usize, usize, usize),
    /// Par plan : poids des colonnes, poids des lignes.
    planes: Vec<(Weights, Weights)>,
}

/// Poids d'une réduction par moyenne de surface, sur un axe (`frames::area_weights`).
type Weights = Vec<Vec<(usize, f64)>>;

fn quarter_444(yuv: &[u8], p: &Planar, w4: usize, h4: usize, out: &mut Vec<u8>, weights: &mut QuarterWeights) {
    out.resize(w4 * h4 * 3 * 2, 0);
    let scale = (1u32 << (16 - p.depth.min(16))) as f64;
    let (cw, ch) = (p.cw(), p.ch());
    let planes = [(0usize, p.w, p.h), (p.w * p.h, cw, ch), (p.w * p.h + cw * ch, cw, ch)];
    // Clé : tailles des plans (la taille de sortie est fixe pour un même `Measurer`).
    if weights.size != (p.w, p.h, cw, ch) || weights.planes.is_empty() {
        weights.size = (p.w, p.h, cw, ch);
        weights.planes = planes.iter().map(|&(_, pw, ph)| (crate::frames::area_weights(pw, w4), crate::frames::area_weights(ph, h4))).collect();
    }
    for (k, &(off, pw, ph)) in planes.iter().enumerate() {
        let (xs, ys) = (&weights.planes[k].0, &weights.planes[k].1);
        let dst = &mut out[k * w4 * h4 * 2..(k + 1) * w4 * h4 * 2];
        let rows = |o0: usize, band: &mut [u8]| {
            let mut line = vec![0u32; pw];
            let mut acc = vec![0f64; w4];
            for (r, orow) in band.chunks_mut(w4 * 2).enumerate() {
                acc.iter_mut().for_each(|a| *a = 0.0);
                for &(sy, fy) in &ys[o0 + r] {
                    read_row(yuv, p, off + sy * pw, &mut line);
                    for (a, wx) in acc.iter_mut().zip(xs) {
                        let s: f64 = wx.iter().map(|&(sx, fx)| line[sx] as f64 * fx).sum();
                        *a += s * fy;
                    }
                }
                for (o, &a) in orow.chunks_exact_mut(2).zip(&acc) {
                    o.copy_from_slice(&((a * scale).round().clamp(0.0, 65535.0) as u16).to_le_bytes());
                }
            }
        };
        use rayon::prelude::*;
        let (_, per) = crate::frames::bands(pw * ph, crate::frames::PARALLEL_MIN / 2, h4);
        dst.par_chunks_mut(per * w4 * 2).enumerate().for_each(|(b, band)| rows(b * per, band));
    }
}

/// Entrelacement image par image par le filtre `idet` de FFmpeg (lecture à part).
pub fn fields(tools: &Tools, path: &Path, container: &str, v: &VideoStream, window: Option<&crate::tools::Window>, ctl: &Control, meter: &crate::control::Meter) -> anyhow::Result<Vec<char>> {
    let tmp = crate::tools::TempDir::new("idet")?;
    let mut child = crate::tools::command(&tools.ffmpeg)
        .current_dir(&tmp.0)
        .args(crate::tools::input_opts(container, window))
        .arg("-i")
        .arg(crate::tools::absolute(path))
        .args(["-map", &format!("0:{}", v.index), "-an", "-sn", "-dn"])
        .args(["-vf", &format!("{}idet,metadata=mode=print:file=stats.txt", measure_format(v).convert)])
        .args(tools.passthrough)
        // Avancement : `-progress` écrit le numéro d'image atteint sur la sortie standard.
        .args(["-progress", "pipe:1", "-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let err_thread = crate::tools::collect_stderr(child.stderr.take().unwrap(), 20);
    for line in crate::tools::lines(child.stdout.take().unwrap()) {
        if ctl.stop_point() {
            let _ = child.kill();
            break;
        }
        if let (Some(n), true) = (line.strip_prefix("frame=").and_then(|n| n.trim().parse::<f64>().ok()), v.frame_rate > 0.0) {
            meter.at(n / v.frame_rate);
        }
    }
    let status = child.wait()?;
    let errors = err_thread.join().unwrap_or_default();
    if ctl.cancelled() {
        return Ok(Vec::new());
    }
    let f = std::fs::File::open(tmp.0.join("stats.txt"));
    if !status.success() || f.is_err() {
        anyhow::bail!("{}", errors.first().cloned().unwrap_or_else(|| format!("ffmpeg exited with code {:?}", status.code())));
    }
    Ok(parse(crate::tools::lines(f?)).into_iter().map(|f| f.field).collect())
}

/// Disposition d'une image YUV planaire : sous-échantillonnage de la chroma (décalages) et bits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Planar {
    pub w: usize,
    pub h: usize,
    pub hsub: u32,
    pub vsub: u32,
    pub depth: u32,
}

impl Planar {
    /// D'après le nom du format FFmpeg (`yuv422p10le`…). None si ce n'est pas un format YUV
    /// planaire connu.
    pub fn of(fmt: &str, w: usize, h: usize) -> Option<Planar> {
        let rest = fmt.strip_prefix("yuvj").or_else(|| fmt.strip_prefix("yuv"))?;
        let (sub, depth) = rest.split_once('p')?;
        let (hsub, vsub) = match sub {
            "444" => (0, 0),
            "422" => (1, 0),
            "420" => (1, 1),
            "411" => (2, 0),
            "440" => (0, 1),
            _ => return None,
        };
        let depth = match depth {
            "" => 8,
            d => d.strip_suffix("le")?.parse().ok()?,
        };
        Some(Planar { w, h, hsub, vsub, depth })
    }

    pub fn cw(&self) -> usize {
        (self.w + (1 << self.hsub) - 1) >> self.hsub
    }

    pub fn ch(&self) -> usize {
        (self.h + (1 << self.vsub) - 1) >> self.vsub
    }

    fn bytes(&self) -> usize {
        if self.depth > 8 { 2 } else { 1 }
    }

    /// Taille d'une image en octets (trois plans à la suite, sans bourrage).
    pub fn frame_size(&self) -> usize {
        (self.w * self.h + 2 * self.cw() * self.ch()) * self.bytes()
    }
}

/// Mesures de niveau d'une image, valeurs et arrondis de `signalstats` (YAVG, SATAVG, BRNG et
/// VREP écrits par FFmpeg avec `%g`, donc 6 chiffres significatifs).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Levels {
    pub ymin: f64,
    pub ylow: f64,
    pub yavg: f64,
    pub yhigh: f64,
    pub ymax: f64,
    pub satavg: f64,
    pub sathigh: f64,
    pub satmax: f64,
    pub brng: f64,
    pub vrep: f64,
}

/// Valeur telle que l'écrit `printf("%g")` : 6 chiffres significatifs.
fn g6(x: f64) -> f64 {
    format!("{x:.5e}").parse().unwrap_or(x)
}

/// Sommes d'une bande de lignes (luminance ou chroma) : tout est entier, les bandes s'ajoutent
/// dans n'importe quel ordre.
struct Part {
    hy: Vec<u32>,
    hsat: Vec<u32>,
    brng: u64,
    vrep: u64,
}

/// Mesures de niveau d'une image YUV planaire (`buf` : plans Y, U, V à la suite, échantillons de
/// 16 bits petit-boutistes au-delà de 8 bits), comme `signalstats` de FFmpeg 8.1 : histogrammes de
/// Y et de la saturation (distance de la chroma au neutre, `hypotf` tronqué), 10 % et 90 %, pixels
/// hors 16-235 / 16-240 (mis à l'échelle des bits), lignes presque identiques à celle située
/// 4 lignes plus haut (écart moyen < 1).
pub fn frame_levels(buf: &[u8], p: &Planar) -> Levels {
    if p.depth > 8 {
        levels_of(Le16(buf), p)
    } else {
        levels_of(Bytes(buf), p)
    }
}

/// Lecture des échantillons d'un plan, sans copie : octets, ou mots de 16 bits petit-boutistes.
trait Samples: Copy + Send + Sync {
    /// Échantillons `start..start + out.len()`.
    fn read(self, start: usize, out: &mut [u32]);
    fn split(self, at: usize) -> (Self, Self);
}

#[derive(Clone, Copy)]
struct Bytes<'a>(&'a [u8]);

#[derive(Clone, Copy)]
struct Le16<'a>(&'a [u8]);

impl Samples for Bytes<'_> {
    fn read(self, start: usize, out: &mut [u32]) {
        let n = out.len();
        for (o, &b) in out.iter_mut().zip(&self.0[start..start + n]) {
            *o = b as u32;
        }
    }
    fn split(self, at: usize) -> (Self, Self) {
        let (a, b) = self.0.split_at(at);
        (Bytes(a), Bytes(b))
    }
}

impl Samples for Le16<'_> {
    fn read(self, start: usize, out: &mut [u32]) {
        let n = out.len();
        for (o, b) in out.iter_mut().zip(self.0[2 * start..2 * (start + n)].chunks_exact(2)) {
            *o = u16::from_le_bytes([b[0], b[1]]) as u32;
        }
    }
    fn split(self, at: usize) -> (Self, Self) {
        let (a, b) = self.0.split_at(2 * at);
        (Le16(a), Le16(b))
    }
}

fn levels_of<S: Samples>(buf: S, p: &Planar) -> Levels {
    let (w, h, cw, ch) = (p.w, p.h, p.cw(), p.ch());
    let size = 1usize << p.depth;
    let (yp, rest) = buf.split(w * h);
    let (up, vp) = rest.split(cw * ch);
    let mult = 1u32 << (p.depth.max(8) - 8);
    let mid = if p.depth > 8 { 1i32 << (p.depth - 1) } else { 128 };
    let bad_c = |c: u32| c < 16 * mult || c > 240 * mult;
    // Saturation : `hypotf` tronqué. Pour des écarts entiers dont la somme des carrés tient
    // exactement dans un f32 (jusqu'à 12 bits), c'est la racine carrée correctement arrondie de
    // cette somme, bien plus rapide.
    let sat = |u: u32, v: u32| -> usize {
        let (du, dv) = (u as i64 - mid as i64, v as i64 - mid as i64);
        let n = du * du + dv * dv;
        if n < 1 << 24 { (n as f32).sqrt() as usize } else { (du as f32).hypot(dv as f32) as usize }
    };
    // Luminance, hors plage et lignes répétées sur les lignes [y0, y1) ; saturation sur les
    // lignes de chroma [c0, c1).
    let part = |y0: usize, y1: usize, c0: usize, c1: usize| {
        let mut r = Part { hy: vec![0; size], hsat: vec![0; size], brng: 0, vrep: 0 };
        // Lignes lues une fois en u32 : boucles simples sur des tranches.
        let (mut cu, mut cv, mut cbad) = (vec![0u32; cw], vec![0u32; cw], vec![false; cw]);
        let (mut line, mut above) = (vec![0u32; w], vec![0u32; w]);
        let mut crow = usize::MAX;
        for y in y0..y1 {
            let yc = y >> p.vsub;
            if yc != crow {
                crow = yc;
                up.read(yc * cw, &mut cu);
                vp.read(yc * cw, &mut cv);
                for ((b, &u), &v) in cbad.iter_mut().zip(&cu).zip(&cv) {
                    *b = bad_c(u) || bad_c(v);
                }
            }
            yp.read(y * w, &mut line);
            for (x, &l) in line.iter().enumerate() {
                r.hy[l as usize] += 1;
                r.brng += (l < 16 * mult || l > 235 * mult || cbad[x >> p.hsub]) as u64;
            }
            if y >= 4 {
                yp.read((y - 4) * w, &mut above);
                let totdiff: u64 = line.iter().zip(&above).map(|(&a, &b)| (a as i64 - b as i64).unsigned_abs()).sum();
                r.vrep += (totdiff < w as u64) as u64;
            }
        }
        for c in c0..c1 {
            up.read(c * cw, &mut cu);
            vp.read(c * cw, &mut cv);
            for (&u, &v) in cu.iter().zip(&cv) {
                r.hsat[sat(u, v).min(size - 1)] += 1;
            }
        }
        r
    };
    // Bandes de luminance et de chroma alignées : autant de bandes des deux côtés.
    let (threads, _) = crate::frames::bands(w * h, crate::frames::PARALLEL_MIN, h.min(ch));
    let parts: Vec<Part> = if threads <= 1 {
        vec![part(0, h, 0, ch)]
    } else {
        use rayon::prelude::*;
        let (py, pc) = (h.div_ceil(threads), ch.div_ceil(threads));
        (0..threads).into_par_iter().map(|k| part((k * py).min(h), ((k + 1) * py).min(h), (k * pc).min(ch), ((k + 1) * pc).min(ch))).collect()
    };
    let (mut hy, mut hsat, mut brng, mut vrep) = (vec![0u64; size], vec![0u64; size], 0u64, 0u64);
    for pt in parts {
        for i in 0..size {
            hy[i] += pt.hy[i] as u64;
            hsat[i] += pt.hsat[i] as u64;
        }
        brng += pt.brng;
        vrep += pt.vrep;
    }
    let (fs, cfs) = ((w * h) as u64, (cw * ch) as u64);
    // lrint(fs * 10 / 100.) : arrondi au pair le plus proche.
    let pct = |n: u64, k: u64| ((n * k) as f64 / 100.0).round_ties_even() as u64;
    // Minimum, 10 %, total, 90 %, maximum d'un histogramme.
    let stats = |hist: &[u64], n: u64| {
        let (lowp, highp) = (pct(n, 10), pct(n, 90));
        let (mut min, mut max, mut low, mut high) = (-1i64, -1i64, -1i64, -1i64);
        let (mut tot, mut acc) = (0u64, 0u64);
        for (v, &c) in hist.iter().enumerate() {
            if min < 0 && c > 0 {
                min = v as i64;
            }
            if c > 0 {
                max = v as i64;
            }
            tot += c * v as u64;
            acc += c;
            if low < 0 && acc >= lowp {
                low = v as i64;
            }
            if high < 0 && acc >= highp {
                high = v as i64;
            }
        }
        (min as f64, low as f64, tot, high as f64, max as f64)
    };
    let (ymin, ylow, toty, yhigh, ymax) = stats(&hy, fs);
    let (_, _, totsat, sathigh, satmax) = stats(&hsat, cfs);
    Levels {
        ymin,
        ylow,
        yavg: g6(toty as f64 / fs as f64),
        yhigh,
        ymax,
        satavg: g6(totsat as f64 / cfs as f64),
        sathigh,
        satmax,
        brng: g6(brng as f64 / fs as f64),
        vrep: g6((vrep * w as u64) as f64 / fs as f64),
    }
}

/// Seuil entier de la zone non noire : une ligne ou une colonne compte si sa luminance moyenne
/// est strictement supérieure (au-dessus de 23,97 en 8 bits, donc au moins 24 en moyenne).
fn active_min_val(depth: u32) -> i64 {
    (ACTIVE_LIMIT * ((1u64 << depth) - 1) as f64).floor() as i64
}

/// Lit la sortie du filtre `metadata` ligne par ligne (le fichier n'est jamais chargé en entier) :
/// entrelacement de `idet`, et valeurs de `signalstats` (référence des tests d'équivalence).
pub fn parse(lines: impl Iterator<Item = String>) -> Vec<FrameStats> {
    let mut frames: Vec<FrameStats> = Vec::new();
    let mut cur: Option<FrameStats> = None;
    let close = |cur: &mut Option<FrameStats>, frames: &mut Vec<FrameStats>| {
        if let Some(f) = cur.take() {
            frames.push(f);
        }
    };
    for line in lines {
        if line.starts_with("frame:") {
            close(&mut cur, &mut frames);
            cur = Some(FrameStats { field: 'u', ..Default::default() });
            continue;
        }
        let (Some(f), Some((k, v))) = (cur.as_mut(), line.split_once('=')) else { continue };
        let (k, v) = (k.trim(), v.trim());
        let num = || v.parse::<f64>().unwrap_or(0.0);
        match k {
            "lavfi.signalstats.YMIN" => f.ymin = num(),
            "lavfi.signalstats.YLOW" => f.ylow = num(),
            "lavfi.signalstats.YAVG" => f.yavg = num(),
            "lavfi.signalstats.YHIGH" => f.yhigh = num(),
            "lavfi.signalstats.YMAX" => f.ymax = num(),
            "lavfi.signalstats.SATAVG" => f.satavg = num(),
            "lavfi.signalstats.SATHIGH" => f.sathigh = num(),
            "lavfi.signalstats.SATMAX" => f.satmax = num(),
            "lavfi.signalstats.BRNG" => f.brng = num(),
            "lavfi.signalstats.VREP" => f.vrep = num(),
            "lavfi.idet.single.current_frame" => {
                f.field = match v {
                    "tff" => 't',
                    "bff" => 'b',
                    "progressive" => 'p',
                    _ => 'u',
                }
            }
            _ => {}
        }
    }
    close(&mut cur, &mut frames);
    frames
}

/// Trame affichée en premier d'après le champ `field_order` de ffprobe : « tt » et « bb »
/// (même ordre codé et affiché), « tb » (haute codée en premier, basse affichée en premier)
/// et « bt » (l'inverse).
fn displayed_first(tagged: &str) -> Option<char> {
    match tagged {
        "tt" | "bt" => Some('t'),
        "bb" | "tb" => Some('b'),
        _ => None,
    }
}

fn median(mut v: Vec<f64>) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

/// Transforme les mesures en événements selon les contrôles cochés.
pub fn detect(stats: &[FrameStats], v: &VideoStream, p: &Profile, ctx: &TcCtx) -> (Vec<Event>, StatsSummary) {
    let mut ev = Vec::new();
    let mf = measure_format(v);
    let sf = (1u32 << (mf.depth - 8)) as f64;
    let bw = BlackWhite::of(v);
    let black = bw.black;
    let min_frames = |id: &str| ((p.v(id) * ctx.rate).round() as i64).max(1);
    let (brng_ratio, gamut_ratio, sat_max) = (p.v("legal.ratio") / 100.0, p.v("gamut.ratio") / 100.0, p.v("saturation.max"));
    let vrep_ratio = p.v("vrep.ratio") / 100.0;
    let n = stats.len();
    let y = |s: &FrameStats| (s.ymin / sf, s.ylow / sf, s.yavg / sf, s.yhigh / sf, s.ymax / sf);

    if p.on("edit_warning") {
        // Bandeau à la même place pendant au moins 3 images (il reste tout le plan).
        let hits: Vec<i64> = (0..n).filter(|&i| stats[i].banner.is_some()).map(|i| i as i64).collect();
        for (a, b) in runs(&hits, 1) {
            if b - a + 1 < 3 {
                continue;
            }
            let (y1, y2, h, hue) = stats[a as usize].banner.unwrap();
            let colour = match hue {
                x if (190.0..=270.0).contains(&x) => "blue",
                x if (15.0..=50.0).contains(&x) => "orange",
                x if !(15.0..=330.0).contains(&x) => "red",
                _ => "coloured",
            };
            let detail = format!(
                "{colour} band across the whole width, {:.0} to {:.0} % of the height, {} frames: analysis message of the editing software (Premiere Pro Warp Stabilizer or Morph Cut) left in the export?",
                y1 as f64 / h as f64 * 100.0,
                (y2 as f64 + 1.0) / h as f64 * 100.0,
                b - a + 1
            );
            ev.push(ctx.event("edit_warning", Severity::Error, a, b, "Editing software warning banner", detail).experimental());
        }
        // Écran uni d'une teinte, fixe : au moins 3 images, toutes identiques à la précédente
        // (sauf la première).
        let hits: Vec<i64> = (0..n).filter(|&i| stats[i].screen.is_some()).map(|i| i as i64).collect();
        for (a, b) in runs(&hits, 0) {
            let still = ((a + 1)..=b).all(|i| stats[i as usize].still);
            if b - a + 1 < 3 || !still {
                continue;
            }
            let (frac, hue) = stats[a as usize].screen.unwrap();
            // Rouge seulement (Premiere Pro, Resolve) : un carton d'une autre couleur est un choix.
            if (20.0..=340.0).contains(&hue) {
                continue;
            }
            let detail = format!(
                "{} frames, {:.0} % of the picture in one red hue, no motion: placeholder of the editing software for a missing clip (Premiere Pro, Resolve)?",
                b - a + 1,
                frac * 100.0
            );
            ev.push(ctx.event("edit_warning", Severity::Error, a, b, "Media offline screen", detail).experimental());
        }
    }
    // Ajoute un événement par plage continue d'images qui vérifient `cond`.
    let mut emit = |id: &str, sev: Severity, min: i64, cond: &dyn Fn(&FrameStats) -> bool, label: &str, detail: &dyn Fn(&[FrameStats]) -> String| {
        let hits: Vec<i64> = (0..n).filter(|&i| cond(&stats[i])).map(|i| i as i64).collect();
        for (a, b) in runs(&hits, 2) {
            if b - a + 1 >= min {
                ev.push(ctx.event(id, sev, a, b, label, detail(&stats[a as usize..=b as usize])));
            }
        }
    };

    if p.on("legal") {
        emit(
            "legal",
            p.legal_severity(),
            min_frames("legal.min_s"),
            &|s| s.brng > brng_ratio,
            "Out of broadcast legal range",
            &|r| {
                let mx = r.iter().map(|s| s.brng).fold(0.0, f64::max);
                let lo = r.iter().map(|s| s.ymin / sf).fold(f64::MAX, f64::min);
                let hi = r.iter().map(|s| s.ymax / sf).fold(0.0, f64::max);
                format!("up to {:.2} % of pixels outside 16-235, Y {lo:.0} to {hi:.0}", mx * 100.0)
            },
        );
    }
    if p.on("levels") {
        // 10 % de l'image collés au noir ou au blanc, hors images entièrement noires.
        emit(
            "levels",
            Severity::Warning,
            min_frames("levels.min_s"),
            &|s| {
                let (_, ylow, yavg, _, _) = y(s);
                bw.at_black(ylow) && yavg > black + 20.0
            },
            CRUSHED_BLACKS,
            &|r| format!("10 % of the picture at black level, over {} frames", r.len()),
        );
        emit(
            "levels",
            Severity::Warning,
            min_frames("levels.min_s"),
            &|s| bw.at_white(y(s).3),
            CLIPPED_HIGHLIGHTS,
            &|r| format!("10 % of the picture at peak white, over {} frames", r.len()),
        );
    }
    if p.on("saturation") {
        emit(
            "saturation",
            Severity::Warning,
            min_frames("saturation.min_s"),
            &|s| s.sathigh / sf > sat_max * 0.75 || s.satmax / sf > sat_max * 1.25,
            "Over-saturation",
            &|r| format!("saturation up to {:.0} (limit {:.0})", r.iter().map(|s| s.satmax / sf).fold(0.0, f64::max), sat_max),
        );
    }
    if p.on("bw") {
        emit(
            "bw",
            Severity::Info,
            ((p.v("bw.min_s") * ctx.rate) as i64).max(1),
            &|s| s.satmax / sf < 2.0 && s.yavg / sf > black + 10.0,
            "Black and white section",
            &|r| format!("no chroma over {} frames", r.len()),
        );
    }
    if p.on("gamut") {
        emit(
            "gamut",
            p.legal_severity(),
            min_frames("gamut.min_s"),
            &|s| s.gamut_over > gamut_ratio,
            "RGB gamut over (above 105 %)",
            &|r| format!("up to {:.2} % of pixels", r.iter().map(|s| s.gamut_over).fold(0.0, f64::max) * 100.0),
        );
        emit(
            "gamut",
            p.legal_severity(),
            min_frames("gamut.min_s"),
            &|s| s.gamut_under > gamut_ratio,
            "RGB gamut under (below -5 %)",
            &|r| format!("up to {:.2} % of pixels", r.iter().map(|s| s.gamut_under).fold(0.0, f64::max) * 100.0),
        );
    }
    if p.on("vrep") {
        emit(
            "vrep",
            Severity::Warning,
            3,
            // VREP = part des lignes identiques à la ligne voisine (0 à 1). Les zones unies en ont
            // naturellement : on ne retient que les images texturées avec une forte proportion
            // (perte de lignes, doublement de lignes d'un agrandissement vertical). Une image dont
            // toutes les lignes sont identiques (mire de barres, dégradé horizontal) n'est pas un défaut.
            &|s| (s.yhigh - s.ylow) / sf > 30.0 && s.vrep > vrep_ratio && s.vrep < 0.95,
            "Repeated lines",
            &|r| format!("up to {:.0} % of lines repeated", r.iter().map(|s| s.vrep).fold(0.0, f64::max) * 100.0),
        );
    }

    // Aspect log : contraste et saturation faibles sur la majorité du fichier.
    let lit: Vec<&FrameStats> = stats.iter().filter(|s| s.yavg / sf > black + 15.0).collect();
    if p.on("log") && lit.len() > 10 {
        let spread = median(lit.iter().map(|s| (s.yhigh - s.ylow) / sf).collect());
        let low = median(lit.iter().map(|s| s.ylow / sf).collect());
        let sat = median(lit.iter().map(|s| s.satavg / sf).collect());
        if spread < 100.0 && low > black + 25.0 && sat < 20.0 {
            ev.push(ctx.whole(
                "log",
                Severity::Warning,
                "Picture looks log-encoded (no LUT applied?)",
                format!("median contrast {spread:.0}, median shadow level {low:.0}, median saturation {sat:.0}"),
            ));
        }
    }

    let (tff, bff, prog) = stats.iter().fold((0u64, 0u64, 0u64), |a, s| match s.field {
        't' => (a.0 + 1, a.1, a.2),
        'b' => (a.0, a.1 + 1, a.2),
        'p' => (a.0, a.1, a.2 + 1),
        _ => a,
    });
    if p.on("interlace") {
        let inter = tff + bff;
        let known = inter + prog;
        let tagged = v.field_order.as_str();
        if known > 0 && inter as f64 / known as f64 > p.v("interlace.ratio") / 100.0 {
            let detected = if tff >= bff { "tt" } else { "bb" };
            if tagged == "progressive" || tagged.is_empty() || tagged == "unknown" {
                ev.push(ctx.whole(
                    "interlace",
                    Severity::Warning,
                    "Interlaced picture in a file flagged as progressive",
                    format!("{}% of frames show combing ({})", inter * 100 / known, if detected == "tt" { "top field first" } else { "bottom field first" }),
                ));
            } else if displayed_first(tagged).is_some_and(|d| !detected.starts_with(d)) {
                ev.push(ctx.whole(
                    "interlace",
                    Severity::Error,
                    "Field order mismatch",
                    format!("file says {tagged}, picture looks {}", if detected == "tt" { "top field first" } else { "bottom field first" }),
                ));
            } else {
                ev.push(ctx.whole("interlace", Severity::Info, "Interlaced file", format!("field order {tagged}")));
            }
        }
    }

    // Zone active la plus fréquente sur les images éclairées.
    let mut areas: HashMap<(i64, i64, i64, i64), usize> = HashMap::new();
    for s in stats.iter().filter(|s| s.yavg / sf > black + 15.0) {
        if let Some(c) = s.crop {
            *areas.entry(c).or_default() += 1;
        }
    }
    let usual = areas.into_iter().max_by_key(|(c, k)| (*k, *c)).map(|(c, _)| c);
    let active = usual.map(|(x1, x2, y1, y2)| format!("{}x{} at {},{}", x2 - x1 + 1, y2 - y1 + 1, x1, y1));

    // Variation de letterbox : sur un fichier à bandes noires, les passages où la bande du haut
    // ou du bas n'a plus sa taille habituelle. Une bande plus petite (image dans la bande) est
    // toujours relevée ; une bande plus grande ne l'est que sur une image claire, parce qu'un
    // bord d'image sombre se confond avec la bande.
    if let (true, Some((_, _, y1, y2))) = (p.on("letterbox"), usual) {
        let (top, bottom) = (y1, v.height as i64 - 1 - y2);
        if top + bottom >= 16 {
            let tol = p.v("letterbox.tolerance");
            let off = |s: &FrameStats| -> Option<(i64, i64)> {
                let (_, _, a, b) = s.crop?;
                let (t, bt) = (a, v.height as i64 - 1 - b);
                let lit = s.yavg / sf > black + 15.0;
                let smaller = (top - t) as f64 > tol || (bottom - bt) as f64 > tol;
                let larger = ((t - top) as f64 > tol || (bt - bottom) as f64 > tol) && s.yavg / sf > black + 40.0;
                (lit && (smaller || larger)).then_some((t, bt))
            };
            let hits: Vec<i64> = (0..n).filter(|&i| off(&stats[i]).is_some()).map(|i| i as i64).collect();
            for (a, b) in runs(&hits, 2) {
                if b - a + 1 >= min_frames("letterbox.min_s") {
                    let (t, bt) = off(&stats[a as usize]).unwrap_or((top, bottom));
                    ev.push(ctx.event("letterbox", Severity::Warning, a, b, "Letterbox size changes", format!("bars {t} px top, {bt} px bottom (usual: {top} and {bottom})")).experimental());
                }
            }
        }
    }

    let summary = StatsSummary {
        y_min: stats.iter().map(|s| s.ymin / sf).fold(f64::MAX, f64::min).min(255.0),
        y_max: stats.iter().map(|s| s.ymax / sf).fold(0.0, f64::max),
        y_avg: if n > 0 { stats.iter().map(|s| s.yavg / sf).sum::<f64>() / n as f64 } else { 0.0 },
        sat_max: stats.iter().map(|s| s.satmax / sf).fold(0.0, f64::max),
        brng_max_percent: stats.iter().map(|s| s.brng).fold(0.0, f64::max) * 100.0,
        gamut_over_max_percent: stats.iter().map(|s| s.gamut_over).fold(0.0, f64::max) * 100.0,
        gamut_under_max_percent: stats.iter().map(|s| s.gamut_under).fold(0.0, f64::max) * 100.0,
        fields_tff: tff,
        fields_bff: bff,
        fields_progressive: prog,
        active_area: active,
        active_height: usual.map(|(_, _, y1, y2)| y2 - y1 + 1),
    };
    (ev, summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::tests::with_bands;

    /// Image 10 bits 4:2:2 de valeurs variées, hors plage comprise, avec des lignes répétées.
    fn image_10bits(w: usize, h: usize) -> (Planar, Vec<u8>) {
        let p = Planar::of("yuv422p10le", w, h).unwrap();
        let n = p.frame_size() / 2;
        let buf = (0..n)
            .flat_map(|i| {
                let row = (i / w).min(h);
                // Lignes 100 à 109 identiques : lignes répétées pour VREP.
                let i = if (100..110).contains(&row) { 100 * w + i % w } else { i };
                ((((i * 7919) ^ (i >> 3)) % 1024) as u16).to_le_bytes()
            })
            .collect();
        (p, buf)
    }

    /// Chaque calcul découpé en bandes donne exactement le résultat d'une seule bande, quel que
    /// soit le nombre de bandes (et de cœurs).
    #[test]
    fn bandes_identiques_a_une_seule() {
        let (p, buf) = image_10bits(1000, 600);
        let one = with_bands(1, || (frame_levels(&buf, &p), active_area(&buf, &p, 50)));
        let mut q1 = Vec::new();
        with_bands(1, || quarter_444(&buf, &p, 250, 150, &mut q1, &mut QuarterWeights::default()));
        for n in [2, 3, 7, 16] {
            assert_eq!(with_bands(n, || (frame_levels(&buf, &p), active_area(&buf, &p, 50))), one, "{n} bandes");
            let mut q = Vec::new();
            with_bands(n, || quarter_444(&buf, &p, 250, 150, &mut q, &mut QuarterWeights::default()));
            assert!(q == q1, "copie au quart, {n} bandes");
        }
    }

    #[test]
    fn lecture_metadata() {
        let txt = "frame:0    pts:0       pts_time:0\nlavfi.signalstats.YMIN=64\nlavfi.signalstats.YMAX=940\nlavfi.idet.single.current_frame=progressive\nframe:1    pts:1\nlavfi.signalstats.YMIN=4\n";
        let f = parse(txt.lines().map(String::from));
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].ymin, 64.0);
        assert_eq!(f[0].field, 'p');
        assert_eq!(f[1].ymin, 4.0);
    }

    /// Zone non noire : sommes exactes par ligne et par colonne, seuil strict.
    #[test]
    fn zone_non_noire_exacte() {
        let p = Planar::of("yuv420p", 64, 40).unwrap();
        let mut buf = vec![128u8; p.frame_size()];
        // Bandes noires de 4 lignes en haut, 6 en bas, 3 colonnes à gauche.
        for y in 0..40 {
            for x in 0..64 {
                if !(4..34).contains(&y) || x < 3 {
                    buf[y * 64 + x] = 16;
                }
            }
        }
        assert_eq!(active_area(&buf, &p, 23), Some((3, 63, 4, 33)));
        // Une ligne de moyenne exactement 23 ne compte pas, 23,1 compte.
        for x in 0..64 {
            buf[2 * 64 + x] = 23;
        }
        assert_eq!(active_area(&buf, &p, 23), Some((3, 63, 4, 33)));
        buf[2 * 64 + 10] = 30;
        assert_eq!(active_area(&buf, &p, 23).map(|c| c.2), Some(2));
        let black = vec![0u8; p.frame_size()];
        assert_eq!(active_area(&black, &p, 23), None);
    }

    /// Copie au quart : moyennes de surface, chroma 4:2:2 ramenée à la même surface, valeurs sur
    /// 16 bits comme swscale (10 bits × 64).
    #[test]
    fn copie_au_quart() {
        let p = Planar::of("yuv422p10le", 16, 8).unwrap();
        let mut px: Vec<u16> = Vec::new();
        for y in 0..8 {
            for x in 0..16 {
                px.push(if x < 4 && y < 4 { 400 } else { 64 + (x as u16 % 4) });
            }
        }
        px.extend(std::iter::repeat_n(512u16, 8 * 8 * 2));
        let buf: Vec<u8> = px.iter().flat_map(|v| v.to_le_bytes()).collect();
        let mut q = Vec::new();
        quarter_444(&buf, &p, 4, 2, &mut q, &mut QuarterWeights::default());
        let at = |plane: usize, i: usize| u16::from_le_bytes([q[(plane * 8 + i) * 2], q[(plane * 8 + i) * 2 + 1]]);
        assert_eq!(at(0, 0), 400 * 64);
        assert_eq!(at(0, 1), ((64.0 + 1.5) * 64.0f64).round() as u16);
        assert_eq!(at(1, 5), 512 * 64);
    }

    #[test]
    fn seuil_de_zone_non_noire() {
        // Même règle que cropdetect=limit=0.094 : moyenne strictement au-dessus de 0,094 × max.
        assert_eq!(active_min_val(8), 23);
        assert_eq!(active_min_val(10), 96);
    }

    #[test]
    fn gamut_blanc_legal_et_rouge_illegal() {
        // Une image 1 pixel : Y=235, U=V=128 en 8 bits -> blanc légal.
        let px = |y: f64, u: f64, v: f64| {
            let mut b = Vec::new();
            for x in [y, u, v] {
                b.extend_from_slice(&((x / 255.0 * 65535.0) as u16).to_le_bytes());
            }
            b
        };
        let g = |b: &[u8]| {
            let p = rgbs(b, 1);
            gamut(1, |i| (p[i].r, p[i].g, p[i].b))
        };
        assert_eq!(g(&px(235.0, 128.0, 128.0)), (0.0, 0.0));
        // Cr très fort avec luma haute : rouge au-delà de 105 %.
        assert!(g(&px(200.0, 128.0, 250.0)).0 > 0.0);
    }

    /// Image au quart en RVB (plage vidéo, BT.709), comme la passe image.
    fn rgbs(buf: &[u8], n: usize) -> Vec<Px> {
        let mut v = Vec::new();
        to_rgb(&Rgb444 { buf, n, full_range: false, kr: 0.2126, kb: 0.0722 }, &mut v);
        v
    }

    /// Image au quart (YUV 4:4:4 16 bits, plage vidéo) : gris moyen, avec les lignes `band`
    /// remplies d'une couleur (Y, U, V en 8 bits).
    fn quarter(w: usize, h: usize, band: std::ops::Range<usize>, c: (f64, f64, f64)) -> Vec<u8> {
        let v16 = |x: f64| ((x / 255.0 * 65535.0) as u16).to_le_bytes();
        let mut planes = [Vec::new(), Vec::new(), Vec::new()];
        for y in 0..h {
            for _ in 0..w {
                let (yy, u, v) = if band.contains(&y) { c } else { (120.0, 128.0, 128.0) };
                planes[0].extend_from_slice(&v16(yy));
                planes[1].extend_from_slice(&v16(u));
                planes[2].extend_from_slice(&v16(v));
            }
        }
        planes.concat()
    }

    #[test]
    fn bandeau_et_ecran_reconnus() {
        // Bleu saturé (BT.709) : Y=50, U=220, V=110 en 8 bits.
        let blue = (50.0, 220.0, 110.0);
        // Image assez grande pour que les calculs se répartissent sur plusieurs tâches.
        let (w, h) = (480, 270);
        // Bandeau de 6 % de la hauteur centré à 50 % : reconnu, à ses lignes.
        let b = quarter(w, h, 127..143, blue);
        assert_eq!(banner(&rgbs(&b, w * h), w, h).map(|x| (x.0, x.1, x.2)), Some((127, 142, 270)));
        assert!(screen(&rgbs(&b, w * h)).is_none());
        // Bande trop haute (20 %) : pas un bandeau.
        let b = quarter(w, h, 108..162, blue);
        assert!(banner(&rgbs(&b, w * h), w, h).is_none());
        // Écran entier de la même teinte : écran, pas bandeau.
        let b = quarter(w, h, 0..h, blue);
        assert!(banner(&rgbs(&b, w * h), w, h).is_none());
        assert!(screen(&rgbs(&b, w * h)).is_some_and(|(frac, _)| frac > 0.99));
    }
}
