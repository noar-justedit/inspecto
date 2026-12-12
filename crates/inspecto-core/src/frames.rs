//! Source d'images : une seule lecture FFmpeg de l'image YUV complète, image par image.
//! - L'image YUV sert à toutes les mesures d'image (`stats::Measurer`).
//! - La luminance 8 bits pleine plage des détecteurs (temporel, bords, netteté, visages) est
//!   calculée ici à partir du plan Y (`gray_from_y`), comme le ferait `format=gray` de FFmpeg :
//!   même arrondi et même tramage, donc mêmes valeurs pour une source non étiquetée ou BT.601.
//!   Pour une source étiquetée BT.709, FFmpeg passe par le RVB (luminance BT.601 du RVB décodé en
//!   BT.709), qui dépend aussi de la chroma ; ici, c'est le plan Y seul. Les valeurs diffèrent
//!   alors un peu sur les couleurs saturées (noirs et gris identiques). En échange, le fichier
//!   n'est décodé qu'une fois.
//! - Sur Mac, le ProRes 4:2:2 est décodé par VideoToolbox (décodeur matériel d'Apple) ; FFmpeg
//!   revient seul au décodage logiciel si VideoToolbox refuse le flux.
//!
//! Les erreurs de décodage écrites par FFmpeg sont relevées.

use crate::control::Control;
use crate::probe::VideoStream;
use crate::stats::Planar;
use crate::tools::Tools;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;

pub struct DecodeReport {
    pub frames: u64,
    pub errors: Vec<String>,
}

/// Nombre maximal de messages d'erreur de FFmpeg gardés par passe.
pub const MAX_ERRORS: usize = 200;

/// Une image décodée : plans Y, U, V à la suite (échantillons de 16 bits petit-boutistes au-delà
/// de 8 bits) et sa luminance 8 bits pleine plage.
pub struct Picture<'a> {
    pub planar: Planar,
    pub yuv: &'a [u8],
    pub gray: &'a [u8],
}

/// Formats YUV dans lesquels FFmpeg livre l'image : ceux qu'accepte `signalstats` (FFmpeg 8.1,
/// `pix_fmts` de `vf_signalstats.c`). Imposés devant la lecture, ils font choisir à FFmpeg la
/// même conversion que devant ce filtre, référence des mesures de niveau.
const DECODE_FORMATS: &str = "yuv444p|yuv422p|yuv420p|yuv411p|yuv440p|yuvj422p|yuvj444p|yuvj420p|yuvj411p|yuvj440p|\
yuv444p9le|yuv422p9le|yuv420p9le|yuv444p10le|yuv422p10le|yuv420p10le|yuv440p10le|yuv444p12le|yuv422p12le|yuv420p12le|yuv440p12le|\
yuv444p14le|yuv422p14le|yuv420p14le|yuv444p16le|yuv422p16le|yuv420p16le";

/// Format YUV choisi par FFmpeg pour ce flux (lu sur la première image avec `showinfo`).
fn decode_format(tools: &Tools, path: &Path, container: &str, v: &VideoStream, window: Option<&crate::tools::Window>, pre: &str) -> anyhow::Result<String> {
    let out = crate::tools::command(&tools.ffmpeg)
        .args(crate::tools::input_opts(container, window))
        // Après les options de lecture, qui demandent les erreurs seules : `showinfo` écrit au
        // niveau « info ».
        .args(["-nostats", "-loglevel", "info"])
        .arg("-i")
        .arg(crate::tools::absolute(path))
        .args(["-map", &format!("0:{}", v.index), "-an", "-sn", "-dn", "-frames:v", "1"])
        .args(["-vf", &format!("{pre}format=pix_fmts={DECODE_FORMATS},showinfo"), "-f", "null", "-"])
        .stdin(Stdio::null())
        .output()?;
    let err = String::from_utf8_lossy(&out.stderr);
    err.lines()
        .filter(|l| l.contains("Parsed_showinfo"))
        .find_map(|l| l.split_whitespace().find_map(|t| t.strip_prefix("fmt:").map(String::from)))
        .ok_or_else(|| anyhow::anyhow!("no picture could be decoded"))
}

/// Décode le flux vidéo `v` et appelle `on_frame(index, image)` pour chaque image.
pub fn for_each_frame(
    tools: &Tools,
    path: &Path,
    container: &str,
    v: &VideoStream,
    window: Option<&crate::tools::Window>,
    ctl: &Control,
    mut on_frame: impl FnMut(u64, &Picture),
) -> anyhow::Result<DecodeReport> {
    anyhow::ensure!(v.width > 0 && v.height > 0, "video stream without dimensions");
    let mf = crate::stats::measure_format(v);
    let fmt = decode_format(tools, path, container, v, window, mf.convert)?;
    let planar = Planar::of(&fmt, v.width as usize, v.height as usize).ok_or_else(|| anyhow::anyhow!("unexpected picture format {fmt}"))?;
    let hw = hardware_decode(v);
    let mut child = crate::tools::command(&tools.ffmpeg)
        .args(crate::tools::input_opts(container, window))
        .args(hw.iter().flat_map(|h| ["-hwaccel", *h]))
        .arg("-i")
        .arg(crate::tools::absolute(path))
        .args(["-map", &format!("0:{}", v.index), "-an", "-sn", "-dn", "-vf", &format!("{}format={fmt}", mf.convert)])
        .args(tools.passthrough)
        .args(["-f", "rawvideo", "-pix_fmt", &fmt, "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let err_thread = crate::tools::collect_stderr(child.stderr.take().unwrap(), MAX_ERRORS);
    let mut out = child.stdout.take().unwrap();
    let full_range = mf.full_range;
    // Un fil lit la sortie pendant que l'image précédente est traitée : le décodage ne s'arrête
    // pas pendant les calculs. Trois tampons circulent entre les deux fils.
    let (free_tx, free_rx) = std::sync::mpsc::channel::<(Vec<u8>, Vec<u8>)>();
    for _ in 0..3 {
        let _ = free_tx.send((vec![0u8; planar.frame_size()], vec![0u8; planar.w * planar.h]));
    }
    let (full_tx, full_rx) = std::sync::mpsc::sync_channel::<(Vec<u8>, Vec<u8>)>(3);
    let (n, failure) = std::thread::scope(|s| {
        let reader = s.spawn(move || loop {
            let Ok((mut b, mut g)) = free_rx.recv() else { return None };
            match out.read_exact(&mut b) {
                Ok(()) => {
                    gray_from_y(&planar, &b, full_range, &mut g);
                    if full_tx.send((b, g)).is_err() {
                        return None;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return None,
                Err(e) => return Some(e),
            }
        });
        let mut n = 0u64;
        for (b, g) in full_rx.iter() {
            // Arrêt demandé : FFmpeg est tué, le fil de lecture finit sur la fin du tuyau.
            if ctl.stop_point() {
                let _ = child.kill();
                break;
            }
            on_frame(n, &Picture { planar, yuv: &b, gray: &g });
            n += 1;
            let _ = free_tx.send((b, g));
        }
        drop((free_tx, full_rx));
        (n, reader.join().unwrap_or(None))
    });
    if failure.is_some() || ctl.cancelled() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let mut errors = err_thread.join().unwrap_or_default();
    if let Some(e) = failure {
        return Err(e.into());
    }
    if !ctl.cancelled() && !status.success() {
        errors.push(format!("ffmpeg exited with code {:?}", status.code()));
    }
    Ok(DecodeReport { frames: n, errors })
}

/// Décodeur matériel demandé à FFmpeg pour ce flux : VideoToolbox sur Mac pour le ProRes 4:2:2
/// (livré en P210, 10 bits, repassé sans perte en `yuv422p10le`). Pas pour le ProRes 4444 : sortie
/// 16 bits ou avec alpha, dont la conversion n'est pas vérifiée. `INSPECTO_NO_HWACCEL=1` le coupe
/// (comparaison avec le décodage logiciel).
pub fn hardware_decode(v: &VideoStream) -> Option<&'static str> {
    let off = std::env::var_os("INSPECTO_NO_HWACCEL").is_some_and(|x| x == "1");
    (cfg!(target_os = "macos") && !off && v.codec == "prores" && v.pix_fmt.starts_with("yuv422p10")).then_some("videotoolbox")
}

/// Tramage 8×8 de swscale (`ff_dither_8x8_128`) pour une sortie 8 bits d'une source de plus de
/// 8 bits.
const DITHER_8X8_128: [[u8; 8]; 8] = [
    [36, 68, 60, 92, 34, 66, 58, 90],
    [100, 4, 124, 28, 98, 2, 122, 26],
    [52, 84, 44, 76, 50, 82, 42, 74],
    [116, 20, 108, 12, 114, 18, 106, 10],
    [32, 64, 56, 88, 38, 70, 62, 94],
    [96, 0, 120, 24, 102, 6, 126, 30],
    [48, 80, 40, 72, 54, 86, 46, 78],
    [112, 16, 104, 8, 118, 22, 110, 14],
];

/// Luminance 8 bits pleine plage à partir du plan Y, calcul de `format=gray` de swscale :
/// échantillon ramené à 15 bits, plage vidéo étendue à la plage pleine (coefficients de
/// `lumRangeToJpeg`), puis retour à 8 bits avec arrondi (8 bits) ou tramage 8×8 (au-delà).
pub fn gray_from_y(p: &Planar, yuv: &[u8], full_range: bool, out: &mut [u8]) {
    // Appelé par le fil de lecture de FFmpeg : ses bandes tournent sur des fils à lui, pas sur
    // les fils de calcul (Rayon), occupés par les mesures de l'image précédente. Les attendre
    // arrêterait la lecture (mesuré : passe image 16 % plus lente).
    let w = p.w;
    let (n, band) = bands(p.w * p.h, PARALLEL_MIN, p.h);
    let fill = |b: usize, chunk: &mut [u8]| {
        for (k, dst) in chunk.chunks_mut(w).enumerate() {
            gray_row(p, yuv, full_range, b * band + k, dst);
        }
    };
    if n <= 1 {
        fill(0, out);
        return;
    }
    std::thread::scope(|s| {
        for (b, chunk) in out.chunks_mut(band * w).enumerate() {
            let fill = &fill;
            s.spawn(move || fill(b, chunk));
        }
    });
}

/// Une ligne `y` de `gray_from_y`.
fn gray_row(p: &Planar, yuv: &[u8], full_range: bool, y: usize, dst: &mut [u8]) {
    let (w, depth) = (p.w, p.depth);
    let dither = &DITHER_8X8_128[y & 7];
    for (x, d) in dst.iter_mut().enumerate() {
        let i = y * w + x;
        let s = if depth > 8 { u16::from_le_bytes([yuv[2 * i], yuv[2 * i + 1]]) as i64 } else { yuv[i] as i64 };
        let y15 = if depth <= 15 { s << (15 - depth) } else { s >> (depth - 15) };
        let v = if full_range { y15 } else { ((y15 * 19078 - 39084288) >> 14).min(32767) };
        let dt = if depth > 8 { dither[x & 7] as i64 } else { 64 };
        *d = ((v + dt) >> 7).clamp(0, 255) as u8;
    }
}

/// Taille d'image (pixels) à partir de laquelle un calcul par image est réparti sur plusieurs
/// cœurs : en dessous, le découpage coûte plus que le calcul.
pub(crate) const PARALLEL_MIN: usize = 500_000;

/// Nombre de fils de calcul (Rayon : un par cœur). Les calculs par image tournent sur ces fils
/// permanents, sans créer de fil à chaque image.
pub(crate) fn workers() -> usize {
    rayon::current_num_threads()
}

/// Découpage en bandes de lignes d'un calcul par image : (nombre de bandes, lignes par bande).
/// Une seule bande sous `min` pixels ou sur un seul cœur. Chaque calcul découpé donne exactement
/// le résultat d'une seule bande : les tests le vérifient en imposant le nombre de bandes
/// (`tests::with_bands`), quel que soit le nombre de cœurs de la machine de test.
pub(crate) fn bands(pixels: usize, min: usize, rows: usize) -> (usize, usize) {
    #[cfg(test)]
    if let Some(n) = tests::FORCED_BANDS.with(|f| f.get()) {
        let n = n.min(rows).max(1);
        return (n, rows.div_ceil(n).max(1));
    }
    let n = if pixels >= min { workers().min(rows).max(1) } else { 1 };
    (n, rows.div_ceil(n).max(1))
}

/// Réduction par moyenne de surface (équivalent de `scale=flags=area`), poids fractionnaires
/// pour les rapports non entiers (ex. 1234 lignes vers 36).
pub struct AreaScaler {
    out_w: usize,
    out_h: usize,
    xs: Vec<Vec<(usize, f32)>>,
    ys: Vec<Vec<(usize, f32)>>,
    src_w: usize,
}

/// Poids de la réduction par moyenne de surface de `src` vers `dst` échantillons : pour chaque
/// échantillon de sortie, les échantillons d'entrée couverts et la part de chacun (somme 1).
/// Seule définition, utilisée par `AreaScaler` et par la copie au quart de `stats`.
pub(crate) fn area_weights(src: usize, dst: usize) -> Vec<Vec<(usize, f64)>> {
    let step = src as f64 / dst as f64;
    (0..dst)
        .map(|o| {
            let (a, b) = (o as f64 * step, (o + 1) as f64 * step);
            let mut v = Vec::new();
            let mut i = a.floor() as usize;
            while (i as f64) < b && i < src {
                v.push((i, (((i + 1) as f64).min(b) - (i as f64).max(a)) / step));
                i += 1;
            }
            v
        })
        .collect()
}

impl AreaScaler {
    pub fn new(src_w: usize, src_h: usize, out_w: usize, out_h: usize) -> Self {
        let f32s = |w: Vec<Vec<(usize, f64)>>| w.into_iter().map(|v| v.into_iter().map(|(i, f)| (i, f as f32)).collect()).collect();
        AreaScaler { out_w, out_h, xs: f32s(area_weights(src_w, out_w)), ys: f32s(area_weights(src_h, out_h)), src_w }
    }

    pub fn scale(&self, src: &[u8], dst: &mut Vec<u8>) {
        dst.clear();
        dst.resize(self.out_w * self.out_h, 0);
        // Chaque ligne de sortie est indépendante : en bandes sur tous les cœurs pour une grande
        // image, avec exactement le même calcul par ligne (résultat identique au bit près).
        use rayon::prelude::*;
        let (threads, per) = bands(src.len(), PARALLEL_MIN, self.out_h);
        if threads <= 1 || self.out_w == 0 {
            self.rows(src, dst, 0);
            return;
        }
        dst.par_chunks_mut(per * self.out_w).enumerate().for_each(|(k, band)| self.rows(src, band, k * per));
    }

    /// Lignes de sortie `first..` dans `out` (une bande entière de lignes).
    fn rows(&self, src: &[u8], out: &mut [u8], first: usize) {
        let mut row = vec![0f32; self.out_w];
        for (i, wy) in self.ys[first..first + out.len() / self.out_w].iter().enumerate() {
            row.iter_mut().for_each(|r| *r = 0.0);
            for &(sy, fy) in wy {
                let line = &src[sy * self.src_w..(sy + 1) * self.src_w];
                for (ox, wx) in self.xs.iter().enumerate() {
                    let mut acc = 0f32;
                    for &(sx, fx) in wx {
                        acc += line[sx] as f32 * fx;
                    }
                    row[ox] += acc * fy;
                }
            }
            for ox in 0..self.out_w {
                out[i * self.out_w + ox] = row[ox].round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    thread_local! {
        /// Nombre de bandes imposé à `bands` pendant un test (fil du test seulement).
        pub(crate) static FORCED_BANDS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    }

    /// Exécute `f` avec `n` bandes de calcul, quel que soit le nombre de cœurs.
    pub(crate) fn with_bands<T>(n: usize, f: impl FnOnce() -> T) -> T {
        FORCED_BANDS.with(|c| c.set(Some(n)));
        let r = f();
        FORCED_BANDS.with(|c| c.set(None));
        r
    }

    #[test]
    fn luminance_depuis_y() {
        // 8 bits plage vidéo : noir 16 → 0, blanc 235 → 255, hors plage écrêté.
        let p = Planar { w: 4, h: 1, hsub: 0, vsub: 0, depth: 8 };
        let mut g = [0u8; 4];
        gray_from_y(&p, &[16, 235, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0], false, &mut g);
        assert_eq!(g, [0, 255, 0, 255]);
        // Plage pleine : copie.
        gray_from_y(&p, &[3, 128, 200, 255, 0, 0, 0, 0, 0, 0, 0, 0], true, &mut g);
        assert_eq!(g, [3, 128, 200, 255]);
        // En bandes sur plusieurs cœurs (image assez grande), même résultat que ligne par ligne.
        let p = Planar { w: 1000, h: 600, hsub: 1, vsub: 0, depth: 10 };
        let yuv: Vec<u8> = (0..p.frame_size() / 2).flat_map(|i| (((i * 7919) % 1024) as u16).to_le_bytes()).collect();
        let mut a = vec![0u8; 600_000];
        gray_from_y(&p, &yuv, false, &mut a);
        let mut b = vec![0u8; 600_000];
        for (y, dst) in b.chunks_mut(1000).enumerate() {
            gray_row(&p, &yuv, false, y, dst);
        }
        assert!(a == b);
    }

    #[test]
    fn moyenne_de_surface_exacte() {
        // 4x2 -> 2x1 : moyennes de blocs 2x2.
        let s = AreaScaler::new(4, 2, 2, 1);
        let mut d = Vec::new();
        s.scale(&[0, 10, 100, 100, 20, 30, 100, 100], &mut d);
        assert_eq!(d, vec![15, 100]);
    }

    /// Grande image : le calcul en bandes donne exactement le résultat d'un seul fil.
    #[test]
    fn bandes_identiques_a_un_seul_fil() {
        let (w, h) = (1920usize, 1080usize);
        let src: Vec<u8> = (0..w * h).map(|i| ((i * 7919 + i / w * 31) % 251) as u8).collect();
        for (ow, oh) in [(256, 144), (256, 107), (64, 36)] {
            let s = AreaScaler::new(w, h, ow, oh);
            let mut par = Vec::new();
            s.scale(&src, &mut par);
            let mut one = vec![0u8; ow * oh];
            s.rows(&src, &mut one, 0);
            assert_eq!(par, one, "{ow}x{oh}");
        }
    }

    #[test]
    fn rapport_non_entier_conserve_la_moyenne() {
        let src = vec![80u8; 1920 * 1234];
        let s = AreaScaler::new(1920, 1234, 64, 36);
        let mut d = Vec::new();
        s.scale(&src, &mut d);
        assert!(d.iter().all(|&v| v == 80));
    }
}
