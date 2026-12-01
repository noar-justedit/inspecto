//! Flux : débit image par image (taille des paquets) et types d'image I/P/B pour les codecs à GOP.

use crate::tools::Tools;
use serde::Serialize;
use std::path::Path;

#[derive(Clone, Debug, Default, Serialize)]
pub struct StreamInfo {
    /// Débit vidéo seconde par seconde (Mbit/s).
    pub video_mbps_per_second: Vec<f64>,
    pub video_mbps_avg: f64,
    pub video_mbps_max: f64,
    /// Comptes de types d'image (codecs à GOP uniquement).
    pub frames_i: u64,
    pub frames_p: u64,
    pub frames_b: u64,
    /// Distance moyenne entre deux images I (codecs à GOP).
    pub gop_avg: Option<f64>,
    pub intra_only: bool,
}

pub fn is_intra(codec: &str) -> bool {
    matches!(codec, "prores" | "prores_raw" | "dnxhd" | "mjpeg" | "jpeg2000" | "v210" | "rawvideo" | "cineform" | "cfhd" | "dpx" | "exr" | "ffv1" | "huffyuv" | "utvideo" | "hap" | "qtrle" | "png" | "tiff")
}

pub fn analyze(tools: &Tools, path: &Path, codec: &str) -> anyhow::Result<StreamInfo> {
    let out = crate::tools::command(&tools.ffprobe)
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "packet=pts_time,dts_time,size,flags", "-of", "csv=p=0"])
        .arg(path)
        .output()?;
    let txt = String::from_utf8_lossy(&out.stdout);
    let mut per_sec: Vec<f64> = Vec::new();
    let mut total = 0f64;
    let mut last_t = 0f64;
    let mut keyframes = Vec::new();
    let mut count = 0u64;
    for line in txt.lines() {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() < 3 {
            continue;
        }
        let t = f[0].parse::<f64>().or_else(|_| f[1].parse::<f64>()).unwrap_or(last_t);
        last_t = t;
        let size: f64 = f[2].parse().unwrap_or(0.0);
        let sec = t.max(0.0) as usize;
        if per_sec.len() <= sec {
            per_sec.resize(sec + 1, 0.0);
        }
        per_sec[sec] += size * 8.0 / 1e6;
        total += size;
        if f.get(3).map(|x| x.contains('K')).unwrap_or(false) {
            keyframes.push(count);
        }
        count += 1;
    }
    let dur = last_t.max(1e-3);
    let mut info = StreamInfo {
        video_mbps_avg: total * 8.0 / 1e6 / dur,
        video_mbps_max: per_sec.iter().cloned().fold(0.0, f64::max),
        video_mbps_per_second: per_sec,
        intra_only: is_intra(codec),
        ..Default::default()
    };
    if !info.intra_only {
        if keyframes.len() > 1 {
            info.gop_avg = Some((keyframes.last().unwrap() - keyframes[0]) as f64 / (keyframes.len() - 1) as f64);
        }
        // Les types P/B demandent un décodage : seulement pour les codecs à GOP.
        let out = crate::tools::command(&tools.ffprobe)
            .args(["-v", "error", "-select_streams", "v:0", "-show_entries", "frame=pict_type", "-of", "csv=p=0"])
            .arg(path)
            .output()?;
        for l in String::from_utf8_lossy(&out.stdout).lines() {
            match l.trim().chars().next() {
                Some('I') => info.frames_i += 1,
                Some('P') => info.frames_p += 1,
                Some('B') => info.frames_b += 1,
                _ => {}
            }
        }
    } else {
        info.frames_i = count;
    }
    Ok(info)
}
