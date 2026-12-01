//! Comparaison avec un fichier source : PSNR et SSIM image par image.
//!
//! Les deux fichiers sont lus depuis leur première image et mis à la définition du fichier
//! analysé. Ils doivent donc commencer sur la même image : aucun recalage automatique.

use crate::event::{runs, Event, Severity, TcCtx};
use crate::tools::Tools;
use serde::Serialize;
use std::path::Path;

#[derive(Clone, Debug, Default, Serialize)]
pub struct CompareSummary {
    pub reference: String,
    pub psnr_y_avg: f64,
    pub psnr_y_min: f64,
    pub ssim_avg: f64,
    pub ssim_min: f64,
    pub frames: usize,
}

fn values(txt: &str, key: &str) -> Vec<f64> {
    txt.lines()
        .filter_map(|l| l.split_whitespace().find_map(|kv| kv.strip_prefix(key)).and_then(|v| if v == "inf" { Some(99.0) } else { v.parse().ok() }))
        .collect()
}

pub fn compare(tools: &Tools, path: &Path, reference: &Path, w: u32, h: u32, psnr_min: f64, ctx: &TcCtx) -> anyhow::Result<(Vec<Event>, CompareSummary)> {
    let tmp = std::env::temp_dir().join(format!("inspecto-cmp-{}", std::process::id()));
    std::fs::create_dir_all(&tmp)?;
    let graph = format!(
        "[0:v:0]setpts=PTS-STARTPTS,format=yuv444p10le,split[a1][a2];\
         [1:v:0]setpts=PTS-STARTPTS,scale={w}:{h}:flags=bicubic,format=yuv444p10le,split[b1][b2];\
         [a1][b1]psnr=stats_file=psnr.log[p];[a2][b2]ssim=stats_file=ssim.log[s]"
    );
    let st = crate::tools::command(&tools.ffmpeg)
        .current_dir(&tmp)
        .args(["-hide_banner", "-nostdin", "-v", "error", "-i"])
        .arg(path)
        .arg("-i")
        .arg(reference)
        .args(["-filter_complex", &graph, "-map", "[p]", "-f", "null", "-", "-map", "[s]", "-f", "null", "-"])
        .status()?;
    let psnr = values(&std::fs::read_to_string(tmp.join("psnr.log")).unwrap_or_default(), "psnr_y:");
    let ssim = values(&std::fs::read_to_string(tmp.join("ssim.log")).unwrap_or_default(), "All:");
    let _ = std::fs::remove_dir_all(&tmp);
    if !st.success() && psnr.is_empty() {
        anyhow::bail!("comparaison impossible");
    }
    let low: Vec<i64> = psnr.iter().enumerate().filter(|(_, v)| **v < psnr_min).map(|(i, _)| i as i64).collect();
    let ev = runs(&low, 2)
        .into_iter()
        .filter(|(a, b)| b - a + 1 >= 3)
        .map(|(a, b)| {
            let worst = psnr[a as usize..=b as usize].iter().cloned().fold(f64::MAX, f64::min);
            ctx.event("compare", Severity::Warning, a, b, "Differs from the source", format!("PSNR down to {worst:.1} dB (limit {psnr_min:.0} dB)"))
        })
        .collect();
    let avg = |v: &[f64]| if v.is_empty() { 0.0 } else { v.iter().sum::<f64>() / v.len() as f64 };
    let summary = CompareSummary {
        reference: reference.display().to_string(),
        psnr_y_avg: avg(&psnr),
        psnr_y_min: psnr.iter().cloned().fold(f64::MAX, f64::min),
        ssim_avg: avg(&ssim),
        ssim_min: ssim.iter().cloned().fold(f64::MAX, f64::min),
        frames: psnr.len(),
    };
    Ok((ev, summary))
}

#[cfg(test)]
mod tests {
    #[test]
    fn lecture_des_journaux() {
        let p = "n:1 mse_avg:1.2 mse_y:1.0 psnr_avg:47.3 psnr_y:48.11 psnr_u:50\nn:2 mse_avg:0 psnr_y:inf\n";
        assert_eq!(super::values(p, "psnr_y:"), vec![48.11, 99.0]);
        let s = "n:1 Y:0.99 U:0.98 V:0.97 All:0.985 (18.2)\n";
        assert_eq!(super::values(s, "All:"), vec![0.985]);
    }
}
