//! Flux : débit image par image (taille des paquets) et types d'image I/P/B pour les codecs à GOP.

use crate::control::Control;
use crate::probe::VideoStream;
use crate::tools::Tools;
use serde::Serialize;
use std::path::Path;
use std::process::Stdio;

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

/// Débit par seconde à partir des paquets (horodatage en secondes, taille en octets).
/// Les horodatages sont ramenés au premier paquet : un flux TS ou MTS ne démarre pas à zéro.
/// Renvoie (débit par seconde, débit moyen, nombre de paquets, positions des images clés).
fn bitrate(packets: impl Iterator<Item = (f64, f64, bool)>, frame_s: f64) -> (Vec<f64>, f64, u64, Vec<u64>) {
    /// Durée maximale suivie seconde par seconde (au-delà, les paquets vont dans la dernière case).
    const MAX_SECONDS: usize = 48 * 3600;
    let mut per_sec: Vec<f64> = Vec::new();
    let (mut total, mut count) = (0f64, 0u64);
    let (mut t_min, mut t_max) = (f64::MAX, f64::MIN);
    let mut first = None;
    let mut keyframes = Vec::new();
    for (t, size, key) in packets {
        if !t.is_finite() || !size.is_finite() {
            continue;
        }
        let t0 = *first.get_or_insert(t);
        (t_min, t_max) = (t_min.min(t), t_max.max(t));
        let sec = ((t - t0).max(0.0) as usize).min(MAX_SECONDS - 1);
        if per_sec.len() <= sec {
            per_sec.resize(sec + 1, 0.0);
        }
        per_sec[sec] += size * 8.0 / 1e6;
        total += size;
        if key {
            keyframes.push(count);
        }
        count += 1;
    }
    let dur = if count > 0 { (t_max - t_min) + frame_s } else { 0.0 };
    let avg = if dur > 0.0 { total * 8.0 / 1e6 / dur } else { 0.0 };
    (per_sec, avg, count, keyframes)
}

/// Lance ffprobe et appelle `on_line` pour chaque ligne de sa sortie. Le processus est tué si
/// l'analyse est arrêtée.
fn probe_lines(tools: &Tools, path: &Path, stream: u32, entries: &str, window: Option<&crate::tools::Window>, ctl: &Control, mut on_line: impl FnMut(&str)) -> anyhow::Result<()> {
    // Portion : lecture limitée par `-read_intervals` (départ calé sur l'image clé précédente,
    // horodatages du fichier : approché pour un fichier qui ne commence pas à 0).
    let interval = window.map(|w| format!("{:.6}%+{:.6}", w.start_s(), w.seconds()));
    let mut child = crate::tools::command(&tools.ffprobe)
        .args(interval.iter().flat_map(|i| ["-read_intervals", i.as_str()]))
        // ffprobe décode sur un seul cœur par défaut : `-threads 0` les prend tous (lecture des
        // types d'images P/B, qui demande un décodage complet).
        .args(["-threads", "0", "-v", "error", "-select_streams", &stream.to_string(), "-show_entries", entries, "-of", "csv=p=0", "-i"])
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let err_thread = crate::tools::collect_stderr(child.stderr.take().unwrap(), 20);
    for line in crate::tools::lines(child.stdout.take().unwrap()) {
        if ctl.stop_point() {
            let _ = child.kill();
            break;
        }
        on_line(&line);
    }
    let status = child.wait()?;
    let errors = err_thread.join().unwrap_or_default();
    if !ctl.cancelled() && !status.success() {
        anyhow::bail!("ffprobe: {}", errors.first().cloned().unwrap_or_else(|| format!("code {:?}", status.code())));
    }
    Ok(())
}

pub fn analyze(tools: &Tools, path: &Path, v: &VideoStream, window: Option<&crate::tools::Window>, ctl: &Control, meter: &crate::control::Meter) -> anyhow::Result<StreamInfo> {
    let mut packets = Vec::new();
    let mut last_t = 0f64;
    let mut first_t = None;
    // Part de la jauge pour les paquets ; le reste va au décodage des types d'images, bien plus long.
    let share = if is_intra(&v.codec) { 1.0 } else { 0.1 };
    probe_lines(tools, path, v.index, "packet=pts_time,dts_time,size,flags", window, ctl, |line| {
        let f: Vec<&str> = line.split(',').collect();
        if f.len() < 3 {
            return;
        }
        let t = f[0].parse::<f64>().or_else(|_| f[1].parse::<f64>()).unwrap_or(last_t);
        last_t = t;
        meter.at((t - *first_t.get_or_insert(t)) * share);
        packets.push((t, f[2].parse().unwrap_or(0.0), f.get(3).is_some_and(|x| x.contains('K'))));
    })?;
    let frame_s = if v.frame_rate > 0.0 { 1.0 / v.frame_rate } else { 0.04 };
    let (per_sec, avg, count, keyframes) = bitrate(packets.into_iter(), frame_s);
    let mut info = StreamInfo {
        video_mbps_avg: avg,
        video_mbps_max: per_sec.iter().cloned().fold(0.0, f64::max),
        video_mbps_per_second: per_sec,
        intra_only: is_intra(&v.codec),
        ..Default::default()
    };
    if !info.intra_only {
        if keyframes.len() > 1 {
            info.gop_avg = Some((keyframes.last().unwrap() - keyframes[0]) as f64 / (keyframes.len() - 1) as f64);
        }
        // Les types P/B demandent un décodage : seulement pour les codecs à GOP.
        let (mut i, mut p, mut b) = (0u64, 0u64, 0u64);
        let (base, mut first) = (meter.total() * share, None);
        probe_lines(tools, path, v.index, "frame=best_effort_timestamp_time,pict_type", window, ctl, |l| {
            let (t, kind) = l.split_once(',').unwrap_or(("", l));
            if let Ok(t) = t.parse::<f64>() {
                meter.at(base + (t - *first.get_or_insert(t)) * (1.0 - share));
            }
            match kind.trim().chars().next() {
                Some('I') => i += 1,
                Some('P') => p += 1,
                Some('B') => b += 1,
                _ => {}
            }
        })?;
        (info.frames_i, info.frames_p, info.frames_b) = (i, p, b);
    } else {
        info.frames_i = count;
    }
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debit_ramene_au_premier_paquet() {
        // Flux qui démarre à 50 000 s (courant en TS) : 2 s à 1 Mo par image, 25 i/s.
        let pk = (0..50).map(|i| (50_000.0 + i as f64 / 25.0, 1_000_000.0, i % 12 == 0));
        let (per_sec, avg, count, keys) = bitrate(pk, 0.04);
        assert_eq!((per_sec.len(), count, keys.len()), (2, 50, 5));
        assert!((avg - 200.0).abs() < 0.5, "{avg}");
        assert!((per_sec[0] - 200.0).abs() < 0.5);
    }

    #[test]
    fn horodatage_geant_sans_allocation_geante() {
        let (per_sec, _, count, _) = bitrate([(0.0, 10.0, true), (3e9, 10.0, false), (f64::NAN, 10.0, false)].into_iter(), 0.04);
        assert!(per_sec.len() <= 48 * 3600 && count == 2);
    }

    #[test]
    fn une_seule_image() {
        let (_, avg, _, _) = bitrate([(0.0, 1_000_000.0, true)].into_iter(), 0.04);
        assert!((avg - 200.0).abs() < 0.5);
    }
}
