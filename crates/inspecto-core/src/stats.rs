//! Passe « mesures » : statistiques par image (signalstats, cropdetect, idet) et gamut RVB.
//!
//! Une seule lecture du fichier : FFmpeg calcule les statistiques sur l'image complète et livre
//! en parallèle une copie réduite au quart en YUV 4:4:4 16 bits, convertie en RVB ici pour
//! mesurer les couleurs hors gamut (EBU R103 : -5 % / 105 %).

use crate::control::Control;
use crate::event::{runs, Event, Severity, TcCtx};
use crate::probe::VideoStream;
use crate::profile::Profile;
use crate::tools::Tools;
use serde::Serialize;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::process::Stdio;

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
    pub tout: f64,
    /// Zone non noire (x1, x2, y1, y2) selon cropdetect.
    pub crop: Option<(i64, i64, i64, i64)>,
    /// 't' tff, 'b' bff, 'p' progressif, 'u' indéterminé.
    pub field: char,
    pub gamut_over: f64,
    pub gamut_under: f64,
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
}

fn kr_kb(color_space: &str) -> (f64, f64) {
    match color_space {
        "bt2020nc" | "bt2020c" | "bt2020" => (0.2627, 0.0593),
        "bt470bg" | "smpte170m" | "bt601" => (0.299, 0.114),
        _ => (0.2126, 0.0722),
    }
}

/// Part des pixels hors gamut par excès et par défaut, sur une image YUV 4:4:4 16 bits.
fn gamut(buf: &[u8], n: usize, full_range: bool, kr: f64, kb: f64) -> (f64, f64) {
    let kg = 1.0 - kr - kb;
    let rd = |plane: usize, i: usize| {
        let o = (plane * n + i) * 2;
        u16::from_le_bytes([buf[o], buf[o + 1]]) as f64 / 65535.0
    };
    let (mut over, mut under) = (0usize, 0usize);
    for i in 0..n {
        let (y, u, v) = (rd(0, i), rd(1, i), rd(2, i));
        let (yy, cb, cr) = if full_range {
            (y, u - 0.5, v - 0.5)
        } else {
            ((y * 255.0 - 16.0) / 219.0, (u * 255.0 - 128.0) / 224.0, (v * 255.0 - 128.0) / 224.0)
        };
        let r = yy + 2.0 * (1.0 - kr) * cr;
        let b = yy + 2.0 * (1.0 - kb) * cb;
        let g = (yy - kr * r - kb * b) / kg;
        let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
        if mx > 1.05 {
            over += 1;
        }
        if mn < -0.05 {
            under += 1;
        }
    }
    (over as f64 / n as f64, under as f64 / n as f64)
}

/// Lance la passe et renvoie une mesure par image.
pub fn measure(tools: &Tools, path: &Path, v: &VideoStream, ctl: &Control) -> anyhow::Result<Vec<FrameStats>> {
    let tmp = std::env::temp_dir().join(format!("inspecto-{}-{}", std::process::id(), rand_suffix()));
    std::fs::create_dir_all(&tmp)?;
    let (w4, h4) = (((v.width / 4).max(2) & !1) as usize, ((v.height / 4).max(2) & !1) as usize);
    let graph = format!(
        "[0:v:0]split=2[a][b];\
         [a]signalstats=stat=tout+vrep+brng,cropdetect=limit=0.094:round=2:reset=1,idet,metadata=mode=print:file=stats.txt[ao];\
         [b]scale={w4}:{h4}:flags=area,format=yuv444p16le[bo]"
    );
    let mut child = crate::tools::command(&tools.ffmpeg)
        .current_dir(&tmp)
        .args(["-hide_banner", "-nostdin", "-v", "error", "-ignore_chapters", "1", "-i"])
        .arg(path)
        .args(["-filter_complex", &graph, "-map", "[ao]", "-f", "null", "-", "-map", "[bo]"])
        .args(tools.passthrough)
        .args(["-f", "rawvideo", "pipe:1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let full_range = v.color_range == "pc";
    let (kr, kb) = kr_kb(&v.color_space);
    let n = w4 * h4;
    let mut buf = vec![0u8; n * 3 * 2];
    let mut gam = Vec::new();
    let mut out = child.stdout.take().unwrap();
    loop {
        if ctl.stop_point() {
            let _ = child.kill();
            break;
        }
        match out.read_exact(&mut buf) {
            Ok(()) => gam.push(gamut(&buf, n, full_range, kr, kb)),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        }
    }
    let _ = child.wait();
    let txt = std::fs::read_to_string(tmp.join("stats.txt")).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&tmp);
    let mut frames = parse(&txt);
    for (f, g) in frames.iter_mut().zip(gam) {
        f.gamut_over = g.0;
        f.gamut_under = g.1;
    }
    Ok(frames)
}

fn rand_suffix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0)
}

fn parse(txt: &str) -> Vec<FrameStats> {
    let mut frames: Vec<FrameStats> = Vec::new();
    let mut kv: HashMap<&str, &str> = HashMap::new();
    let flush = |kv: &mut HashMap<&str, &str>, frames: &mut Vec<FrameStats>| {
        if kv.is_empty() {
            return;
        }
        let g = |k: &str| kv.get(k).and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0);
        let crop = match (kv.get("lavfi.cropdetect.x1"), kv.get("lavfi.cropdetect.x2"), kv.get("lavfi.cropdetect.y1"), kv.get("lavfi.cropdetect.y2")) {
            (Some(a), Some(b), Some(c), Some(d)) => match (a.parse(), b.parse(), c.parse(), d.parse()) {
                (Ok(a), Ok(b), Ok(c), Ok(d)) => Some((a, b, c, d)),
                _ => None,
            },
            _ => None,
        };
        let field = match kv.get("lavfi.idet.single.current_frame").copied() {
            Some("tff") => 't',
            Some("bff") => 'b',
            Some("progressive") => 'p',
            _ => 'u',
        };
        frames.push(FrameStats {
            ymin: g("lavfi.signalstats.YMIN"),
            ylow: g("lavfi.signalstats.YLOW"),
            yavg: g("lavfi.signalstats.YAVG"),
            yhigh: g("lavfi.signalstats.YHIGH"),
            ymax: g("lavfi.signalstats.YMAX"),
            satavg: g("lavfi.signalstats.SATAVG"),
            sathigh: g("lavfi.signalstats.SATHIGH"),
            satmax: g("lavfi.signalstats.SATMAX"),
            brng: g("lavfi.signalstats.BRNG"),
            vrep: g("lavfi.signalstats.VREP"),
            tout: g("lavfi.signalstats.TOUT"),
            crop,
            field,
            ..Default::default()
        });
        kv.clear();
    };
    for line in txt.lines() {
        if line.starts_with("frame:") {
            flush(&mut kv, &mut frames);
        } else if let Some((k, v)) = line.split_once('=') {
            kv.insert(k.trim(), v.trim());
        }
    }
    flush(&mut kv, &mut frames);
    frames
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
    let depth = v.bit_depth.unwrap_or(8).clamp(8, 16);
    let sf = (1u32 << (depth - 8)) as f64;
    let full = v.color_range == "pc";
    let (black, white) = if full { (0.0, 255.0) } else { (16.0, 235.0) };
    let min_frames = |id: &str| ((p.v(id) * ctx.rate).round() as i64).max(1);
    let (brng_ratio, gamut_ratio, sat_max) = (p.v("legal.ratio") / 100.0, p.v("gamut.ratio") / 100.0, p.v("saturation.max"));
    let vrep_ratio = p.v("vrep.ratio") / 100.0;
    let n = stats.len();
    let y = |s: &FrameStats| (s.ymin / sf, s.ylow / sf, s.yavg / sf, s.yhigh / sf, s.ymax / sf);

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
                ylow <= black + 1.0 && yavg > black + 20.0
            },
            "Crushed blacks",
            &|r| format!("10 % of the picture at black level, over {} frames", r.len()),
        );
        emit(
            "levels",
            Severity::Warning,
            min_frames("levels.min_s"),
            &|s| y(s).3 >= white - 1.0,
            "Clipped highlights",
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
            } else if !tagged.starts_with(detected) {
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
    let active = areas.into_iter().max_by_key(|(_, k)| *k).map(|((x1, x2, y1, y2), _)| {
        format!("{}x{} at {},{}", x2 - x1 + 1, y2 - y1 + 1, x1, y1)
    });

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
    };
    (ev, summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lecture_metadata() {
        let txt = "frame:0    pts:0       pts_time:0\nlavfi.signalstats.YMIN=64\nlavfi.signalstats.YMAX=940\nlavfi.idet.single.current_frame=progressive\nlavfi.cropdetect.x1=0\nlavfi.cropdetect.x2=1919\nlavfi.cropdetect.y1=0\nlavfi.cropdetect.y2=1079\nframe:1    pts:1\nlavfi.signalstats.YMIN=4\n";
        let f = parse(txt);
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].ymin, 64.0);
        assert_eq!(f[0].field, 'p');
        assert_eq!(f[0].crop, Some((0, 1919, 0, 1079)));
        assert_eq!(f[1].ymin, 4.0);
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
        assert_eq!(gamut(&px(235.0, 128.0, 128.0), 1, false, 0.2126, 0.0722), (0.0, 0.0));
        // Cr très fort avec luma haute : rouge au-delà de 105 %.
        assert!(gamut(&px(200.0, 128.0, 250.0), 1, false, 0.2126, 0.0722).0 > 0.0);
    }
}
