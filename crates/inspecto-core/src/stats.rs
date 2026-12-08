//! Passe « mesures » : statistiques par image (signalstats, idet), zone non noire et gamut RVB.
//!
//! Seulement des filtres LGPL : le FFmpeg livré avec inspecto est compilé sans `--enable-gpl`
//! (`cropdetect`, par exemple, n'y existe pas).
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
use std::io::{BufRead, Read};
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
    /// Zone non noire (x1, x2, y1, y2) : premières et dernières lignes et colonnes dont la
    /// luminance moyenne dépasse `ACTIVE_LIMIT` (même règle que le filtre cropdetect).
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

/// Lance la passe et renvoie une mesure par image. Une passe qui échoue est une erreur :
/// elle ne doit jamais passer pour « aucun défaut ». `idet` : détection d'entrelacement (lente,
/// environ 5 fois la durée de la passe sur un long métrage).
pub fn measure(tools: &Tools, path: &Path, container: &str, v: &VideoStream, ctl: &Control, meter: &crate::control::Meter, idet: bool) -> anyhow::Result<Vec<FrameStats>> {
    anyhow::ensure!(v.width > 0 && v.height > 0, "video stream without dimensions");
    let tmp = crate::tools::TempDir::new("stats")?;
    let mf = measure_format(v);
    let (w4, h4) = (((v.width / 4).max(2) & !1) as usize, ((v.height / 4).max(2) & !1) as usize);
    let graph = format!(
        "[0:{idx}]{pre}split=4[a][b][r][c];\
         [a]signalstats=stat=tout+vrep+brng{idet},metadata=mode=print:file=stats.txt[ao];\
         [r]extractplanes=y,{rows},bbox=min_val={lim},metadata=mode=print:file=rows.txt[ro];\
         [c]extractplanes=y,{cols},bbox=min_val={lim},metadata=mode=print:file=cols.txt[co];\
         [b]scale={w4}:{h4}:flags=area,format=yuv444p16le[bo]",
        idx = v.index,
        pre = mf.convert,
        idet = if idet { ",idet" } else { "" },
        lim = active_min_val(mf.depth),
        rows = area_steps(v.width as usize, true),
        cols = area_steps(v.height as usize, false),
    );
    let mut child = crate::tools::command(&tools.ffmpeg)
        .current_dir(&tmp.0)
        .args(crate::tools::input_opts(container))
        .arg("-i")
        .arg(crate::tools::absolute(path))
        .args(["-filter_complex", &graph, "-map", "[ao]", "-map", "[ro]", "-map", "[co]", "-f", "null", "-", "-map", "[bo]"])
        .args(tools.passthrough)
        .args(["-f", "rawvideo", "pipe:1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let err_thread = crate::tools::collect_stderr(child.stderr.take().unwrap(), 20);
    let n = w4 * h4;
    let mut buf = vec![0u8; n * 3 * 2];
    let mut gam = Vec::new();
    let mut out = child.stdout.take().unwrap();
    let mut failure = None;
    loop {
        if ctl.stop_point() {
            break;
        }
        match out.read_exact(&mut buf) {
            Ok(()) => {
                gam.push(gamut(&buf, n, mf.full_range, mf.kr, mf.kb));
                if v.frame_rate > 0.0 {
                    meter.at(gam.len() as f64 / v.frame_rate);
                }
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
    let errors = err_thread.join().unwrap_or_default();
    if let Some(e) = failure {
        return Err(e.into());
    }
    if ctl.cancelled() {
        return Ok(Vec::new());
    }
    let mut frames = match std::fs::File::open(tmp.0.join("stats.txt")) {
        Ok(f) => parse(std::io::BufReader::new(f).lines().map_while(Result::ok)),
        Err(_) => Vec::new(),
    };
    if !status.success() || frames.is_empty() {
        anyhow::bail!("{}", errors.first().cloned().unwrap_or_else(|| format!("ffmpeg exited with code {:?}", status.code())));
    }
    for (f, g) in frames.iter_mut().zip(gam) {
        f.gamut_over = g.0;
        f.gamut_under = g.1;
    }
    let read_bbox = |name: &str, lo: &str, hi: &str| match std::fs::File::open(tmp.0.join(name)) {
        Ok(f) => parse_bbox(std::io::BufReader::new(f).lines().map_while(Result::ok), lo, hi),
        Err(_) => Vec::new(),
    };
    let rows = read_bbox("rows.txt", "lavfi.bbox.y1", "lavfi.bbox.y2");
    let cols = read_bbox("cols.txt", "lavfi.bbox.x1", "lavfi.bbox.x2");
    for (i, f) in frames.iter_mut().enumerate() {
        if let (Some(Some((y1, y2))), Some(Some((x1, x2)))) = (rows.get(i), cols.get(i)) {
            f.crop = Some((*x1, *x2, *y1, *y2));
        }
    }
    Ok(frames)
}

/// Valeur de `bbox` équivalente au seuil `ACTIVE_LIMIT` : `bbox` garde les valeurs strictement
/// supérieures, une moyenne au-dessus de 23,97 (8 bits) est donc une moyenne d'au moins 24.
fn active_min_val(depth: u32) -> i64 {
    (ACTIVE_LIMIT * ((1u64 << depth) - 1) as f64).floor() as i64
}

/// Réduit l'image à une colonne (`horizontal`) ou une ligne de moyennes, par étapes d'au plus
/// 8 pour 1 : en une seule étape, la moyenne `area` de swscale est fausse au-delà d'environ
/// 200 pour 1 (Y=28 donne 14 en 1080p ; vérifié avec FFmpeg 8.1).
fn area_steps(mut n: usize, horizontal: bool) -> String {
    let mut steps = Vec::new();
    while n > 1 {
        n = n.div_ceil(8);
        steps.push(if horizontal { format!("scale={n}:ih:flags=area") } else { format!("scale=iw:{n}:flags=area") });
    }
    if steps.is_empty() {
        steps.push("null".into());
    }
    steps.join(",")
}

/// Lit la sortie de `bbox` (après réduction à une colonne ou une ligne de moyennes), rangée par
/// numéro d'image : `bbox` n'écrit rien pour une image entièrement noire (pas même sa ligne
/// `frame:`), ces images restent à `None`.
fn parse_bbox(lines: impl Iterator<Item = String>, lo: &str, hi: &str) -> Vec<Option<(i64, i64)>> {
    let mut out: Vec<Option<(i64, i64)>> = Vec::new();
    let mut cur = (None::<i64>, None::<i64>);
    let mut open: Option<usize> = None;
    let store = |out: &mut Vec<Option<(i64, i64)>>, n: usize, v: Option<(i64, i64)>| {
        if out.len() <= n {
            out.resize(n + 1, None);
        }
        out[n] = v;
    };
    for line in lines {
        if let Some(rest) = line.strip_prefix("frame:") {
            if let Some(n) = open {
                store(&mut out, n, cur.0.zip(cur.1));
            }
            open = rest.split_whitespace().next().and_then(|x| x.parse().ok());
            cur = (None, None);
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == lo {
                cur.0 = v.trim().parse().ok();
            } else if k.trim() == hi {
                cur.1 = v.trim().parse().ok();
            }
        }
    }
    if let Some(n) = open {
        store(&mut out, n, cur.0.zip(cur.1));
    }
    out
}

/// Lit la sortie du filtre `metadata` ligne par ligne (le fichier n'est jamais chargé en entier).
fn parse(lines: impl Iterator<Item = String>) -> Vec<FrameStats> {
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
            "lavfi.signalstats.TOUT" => f.tout = num(),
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
    let full = mf.full_range;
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
            } else if displayed_first(tagged).is_some_and(|d| Some(d) != detected.chars().next()) {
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

    #[test]
    fn lecture_metadata() {
        let txt = "frame:0    pts:0       pts_time:0\nlavfi.signalstats.YMIN=64\nlavfi.signalstats.YMAX=940\nlavfi.idet.single.current_frame=progressive\nframe:1    pts:1\nlavfi.signalstats.YMIN=4\n";
        let f = parse(txt.lines().map(String::from));
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].ymin, 64.0);
        assert_eq!(f[0].field, 'p');
        assert_eq!(f[1].ymin, 4.0);
    }

    #[test]
    fn zone_non_noire_lue_image_par_image() {
        // Comme FFmpeg l'écrit : les images 1 et 2 (noires) n'ont aucune entrée.
        let txt = "frame:0    pts:0\nlavfi.bbox.x1=0\nlavfi.bbox.x2=0\nlavfi.bbox.y1=140\nlavfi.bbox.y2=939\nframe:3    pts:3\nlavfi.bbox.y1=0\nlavfi.bbox.y2=1079\n";
        let r = parse_bbox(txt.lines().map(String::from), "lavfi.bbox.y1", "lavfi.bbox.y2");
        assert_eq!(r, vec![Some((140, 939)), None, None, Some((0, 1079))]);
    }

    #[test]
    fn reduction_par_etapes() {
        assert_eq!(area_steps(1920, true), "scale=240:ih:flags=area,scale=30:ih:flags=area,scale=4:ih:flags=area,scale=1:ih:flags=area");
        assert_eq!(area_steps(1, false), "null");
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
        assert_eq!(gamut(&px(235.0, 128.0, 128.0), 1, false, 0.2126, 0.0722), (0.0, 0.0));
        // Cr très fort avec luma haute : rouge au-delà de 105 %.
        assert!(gamut(&px(200.0, 128.0, 250.0), 1, false, 0.2126, 0.0722).0 > 0.0);
    }
}
