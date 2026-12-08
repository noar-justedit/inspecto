//! Source d'images : FFmpeg décode le flux vidéo et livre la luminance 8 bits pleine plage.
//!
//! `format=gray` convertit la plage vidéo (noir 16) en plage pleine (noir 0), ce que supposent
//! les seuils de noir des détecteurs. Les erreurs de décodage écrites par FFmpeg sont relevées.

use crate::control::Control;
use crate::probe::VideoStream;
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

/// Décode le flux vidéo `v` et appelle `on_frame(index, luma)` pour chaque image.
pub fn for_each_gray_frame(
    tools: &Tools,
    path: &Path,
    container: &str,
    v: &VideoStream,
    window: Option<&crate::tools::Window>,
    ctl: &Control,
    mut on_frame: impl FnMut(u64, &[u8]),
) -> anyhow::Result<DecodeReport> {
    let size = v.width as usize * v.height as usize;
    anyhow::ensure!(size > 0, "video stream without dimensions");
    let mut child = crate::tools::command(&tools.ffmpeg)
        .args(crate::tools::input_opts(container, window))
        .arg("-i")
        .arg(path)
        .args(["-map", &format!("0:{}", v.index), "-an", "-sn", "-dn", "-vf", "format=gray"])
        .args(tools.passthrough)
        .args(["-f", "rawvideo", "-pix_fmt", "gray", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let err_thread = crate::tools::collect_stderr(child.stderr.take().unwrap(), MAX_ERRORS);
    let mut buf = vec![0u8; size];
    let mut out = child.stdout.take().unwrap();
    let mut n = 0u64;
    let mut failure = None;
    loop {
        if ctl.stop_point() {
            break;
        }
        match out.read_exact(&mut buf) {
            Ok(()) => {
                on_frame(n, &buf);
                n += 1;
            }
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => {
                failure = Some(e);
                break;
            }
        }
    }
    if ctl.cancelled() || failure.is_some() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let mut errors = err_thread.join().unwrap_or_default();
    if let Some(e) = failure {
        return Err(e.into());
    }
    if !status.success() && !ctl.cancelled() {
        errors.push(format!("ffmpeg exited with code {:?}", status.code()));
    }
    Ok(DecodeReport { frames: n, errors })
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

fn axis(src: usize, dst: usize) -> Vec<Vec<(usize, f32)>> {
    let step = src as f64 / dst as f64;
    (0..dst)
        .map(|o| {
            let a = o as f64 * step;
            let b = a + step;
            let mut v = Vec::new();
            let mut i = a.floor() as usize;
            while (i as f64) < b && i < src {
                let lo = (i as f64).max(a);
                let hi = ((i + 1) as f64).min(b);
                if hi > lo {
                    v.push((i, ((hi - lo) / step) as f32));
                }
                i += 1;
            }
            v
        })
        .collect()
}

impl AreaScaler {
    pub fn new(src_w: usize, src_h: usize, out_w: usize, out_h: usize) -> Self {
        AreaScaler { out_w, out_h, xs: axis(src_w, out_w), ys: axis(src_h, out_h), src_w }
    }

    pub fn scale(&self, src: &[u8], dst: &mut Vec<u8>) {
        dst.clear();
        dst.resize(self.out_w * self.out_h, 0);
        let mut row = vec![0f32; self.out_w];
        for (oy, wy) in self.ys.iter().enumerate() {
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
                dst[oy * self.out_w + ox] = row[ox].round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moyenne_de_surface_exacte() {
        // 4x2 -> 2x1 : moyennes de blocs 2x2.
        let s = AreaScaler::new(4, 2, 2, 1);
        let mut d = Vec::new();
        s.scale(&[0, 10, 100, 100, 20, 30, 100, 100], &mut d);
        assert_eq!(d, vec![15, 100]);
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
