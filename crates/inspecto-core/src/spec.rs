//! Spec de livraison : caractéristiques techniques qu'un fichier doit avoir (PAD d'une chaîne,
//! cahier des charges d'un client). Chaque champ vide signifie « non vérifié ».
//!
//! On ne compare que ce que le fichier déclare (ffprobe) : un fichier qui annonce BT.709 avec
//! une image dans un autre espace n'est pas détecté ici.

use crate::event::{Event, Severity, TcCtx};
use crate::probe::{AudioStream, MediaInfo, VideoStream};
use serde::{Deserialize, Serialize};

/// Cadences standard : (libellé, numérateur, dénominateur). La comparaison se fait sur la
/// fraction exacte déclarée par le fichier, sans tolérance : « 29.97 » vaut 30000/1001.
pub const FRAME_RATES: &[(&str, u64, u64)] = &[
    ("23.976", 24000, 1001),
    ("24", 24, 1),
    ("25", 25, 1),
    ("29.97", 30000, 1001),
    ("30", 30, 1),
    ("48", 48, 1),
    ("50", 50, 1),
    ("59.94", 60000, 1001),
    ("60", 60, 1),
];

/// Codecs vidéo proposés : (identifiant, libellé, nom ffprobe, texte attendu dans le profil).
pub const VIDEO_CODECS: &[(&str, &str, &str, &str)] = &[
    ("prores_proxy", "ProRes 422 Proxy", "prores", "Proxy"),
    ("prores_lt", "ProRes 422 LT", "prores", "LT"),
    ("prores_422", "ProRes 422", "prores", "Standard"),
    ("prores_hq", "ProRes 422 HQ", "prores", "HQ"),
    ("prores_4444", "ProRes 4444", "prores", "4444"),
    ("prores_xq", "ProRes 4444 XQ", "prores", "XQ"),
    ("dnxhd", "DNxHD", "dnxhd", "DNXHD"),
    ("dnxhr", "DNxHR", "dnxhd", "DNXHR"),
    ("mpeg2_422", "MPEG-2 4:2:2 (XDCAM HD422)", "mpeg2video", "4:2:2"),
    ("mpeg2", "MPEG-2", "mpeg2video", ""),
    ("avc_intra", "AVC-Intra / XAVC Intra", "h264", "INTRA"),
    ("h264", "H.264", "h264", ""),
    ("hevc", "H.265 / HEVC", "hevc", ""),
    ("jpeg2000", "JPEG 2000", "jpeg2000", ""),
];

pub const CONTAINERS: &[&str] = &["mxf", "mov", "mp4", "mkv", "ts"];
pub const CHROMA: &[&str] = &["4:2:0", "4:2:2", "4:4:4"];
pub const COLORS: &[(&str, &str)] = &[("bt709", "BT.709"), ("bt2020", "BT.2020"), ("bt601", "BT.601")];
pub const AUDIO_CODECS: &[(&str, &str)] = &[("pcm", "PCM"), ("aac", "AAC"), ("ac3", "Dolby Digital (AC-3)"), ("eac3", "Dolby Digital Plus"), ("mp2", "MPEG Layer II")];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scan {
    Progressive,
    /// Entrelacé, trame haute affichée en premier.
    InterlacedTff,
    /// Entrelacé, trame basse affichée en premier.
    InterlacedBff,
}

impl Scan {
    pub const ALL: [Scan; 3] = [Scan::Progressive, Scan::InterlacedTff, Scan::InterlacedBff];

    pub fn label(self) -> &'static str {
        match self {
            Scan::Progressive => "Progressive",
            Scan::InterlacedTff => "Interlaced, top field first",
            Scan::InterlacedBff => "Interlaced, bottom field first",
        }
    }

    fn of(field_order: &str) -> Option<Scan> {
        match field_order {
            "progressive" => Some(Scan::Progressive),
            "tt" | "bt" => Some(Scan::InterlacedTff),
            "bb" | "tb" => Some(Scan::InterlacedBff),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Range {
    Legal,
    Full,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeliverySpec {
    pub name: String,
    /// Document d'où viennent les valeurs (affiché dans le rapport).
    pub source: String,
    pub containers: Vec<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Libellés de `FRAME_RATES`.
    pub frame_rates: Vec<String>,
    pub scan: Vec<Scan>,
    /// Identifiants de `VIDEO_CODECS`.
    pub video_codecs: Vec<String>,
    pub video_bit_depth: Option<u32>,
    pub chroma: Vec<String>,
    /// Identifiants de `COLORS`.
    pub colors: Vec<String>,
    pub range: Option<Range>,
    /// Débit vidéo en Mbit/s.
    pub video_mbps_min: Option<f64>,
    pub video_mbps_max: Option<f64>,
    pub audio_tracks: Option<u32>,
    pub audio_channels_per_track: Option<u32>,
    /// Identifiants de `AUDIO_CODECS`.
    pub audio_codecs: Vec<String>,
    pub audio_sample_rate: Option<u32>,
    pub audio_bit_depth: Option<u32>,
    pub start_tc: Option<String>,
    pub duration_min_s: Option<f64>,
    pub duration_max_s: Option<f64>,
    /// Le programme doit démarrer sur une heure ronde (une amorce peut le précéder).
    pub program_on_hour: bool,
    /// Hauteurs utiles permises, en lignes (à ±4 lignes près). Vide : non vérifié.
    pub active_heights: Vec<u32>,
}

/// Écart toléré sur la hauteur utile : ±2 lignes par trame, soit ±4 lignes d'image.
pub const ACTIVE_HEIGHT_TOLERANCE: i64 = 4;

impl DeliverySpec {
    pub fn from_json(txt: &str) -> anyhow::Result<DeliverySpec> {
        Ok(serde_json::from_str(txt)?)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

/// Fraction réduite d'une cadence ffprobe (« 30000/1001 », « 25/1 », « 25 »).
pub fn fraction(raw: &str) -> Option<(u64, u64)> {
    let (n, d) = match raw.split_once('/') {
        Some((n, d)) => (n.trim().parse::<u64>().ok()?, d.trim().parse::<u64>().ok()?),
        None => (raw.trim().parse::<u64>().ok()?, 1),
    };
    if n == 0 || d == 0 {
        return None;
    }
    let g = gcd(n, d);
    Some((n / g, d / g))
}

/// Libellé de la cadence standard exactement égale à l'une des cadences déclarées.
pub fn frame_rate_label(v: &VideoStream) -> Option<&'static str> {
    [&v.r_frame_rate, &v.frame_rate_raw].into_iter().filter_map(|r| fraction(r)).find_map(|f| FRAME_RATES.iter().find(|(_, n, d)| (*n, *d) == f).map(|(l, _, _)| *l))
}

pub fn chroma_of(pix_fmt: &str) -> Option<&'static str> {
    if pix_fmt.contains("420") || pix_fmt.starts_with("nv12") || pix_fmt.starts_with("p010") {
        Some("4:2:0")
    } else if pix_fmt.contains("422") || pix_fmt.starts_with("uyvy") || pix_fmt.starts_with("yuyv") {
        Some("4:2:2")
    } else if pix_fmt.contains("444") || pix_fmt.starts_with("rgb") || pix_fmt.starts_with("bgr") || pix_fmt.starts_with("gbr") {
        Some("4:4:4")
    } else {
        None
    }
}

fn color_of(v: &str) -> Option<&'static str> {
    match v {
        "bt709" => Some("bt709"),
        "bt2020" | "bt2020nc" | "bt2020c" | "bt2020-10" | "bt2020-12" | "smpte2084" | "arib-std-b67" => Some("bt2020"),
        "bt470bg" | "smpte170m" | "bt601" => Some("bt601"),
        _ => None,
    }
}

fn codec_matches(id: &str, v: &VideoStream) -> bool {
    VIDEO_CODECS.iter().any(|(i, _, name, prof)| *i == id && v.codec == *name && v.profile.to_uppercase().contains(&prof.to_uppercase()))
}

fn audio_codec_matches(id: &str, a: &AudioStream) -> bool {
    match id {
        "pcm" => a.codec.starts_with("pcm_"),
        other => a.codec == other,
    }
}

fn audio_bits(a: &AudioStream) -> Option<u32> {
    a.bit_depth.or_else(|| ["8", "16", "24", "32", "64"].iter().find(|b| a.codec.starts_with("pcm_") && a.codec[5..].starts_with(*b)).and_then(|b| b.parse().ok()))
}

fn list(v: &[String]) -> String {
    v.join(" or ")
}

/// Mesures faites par l'analyse, dont la spec a besoin en plus des infos du fichier.
pub struct Measured<'a> {
    /// Débit vidéo moyen mesuré (Mbit/s), si la passe « débit » a tourné.
    pub video_mbps: Option<f64>,
    /// Hauteur utile la plus fréquente (lignes), si la passe « mesures » a tourné.
    pub active_height: Option<i64>,
    /// Luminance moyenne d'une image (0 à 255), si une passe image a tourné.
    pub luma: &'a dyn Fn(i64) -> Option<f64>,
    pub frames: i64,
}

/// Compare le fichier à la spec : une erreur par écart.
pub fn check(spec: &DeliverySpec, info: &MediaInfo, m: &Measured, ctx: &TcCtx) -> Vec<Event> {
    let mut ev = Vec::new();
    let mut bad = |sev: Severity, what: &str, found: String, want: String| {
        ev.push(ctx.whole("spec", sev, format!("Spec: {what}"), format!("{found} (spec: {want})")));
    };
    let err = Severity::Error;

    if !spec.containers.is_empty() {
        let c = info.container_short();
        if !spec.containers.contains(&c) {
            bad(err, "container", c, list(&spec.containers));
        }
    }
    if let Some(v) = info.main_video() {
        if spec.width.is_some_and(|w| w != v.width) || spec.height.is_some_and(|h| h != v.height) {
            let any = |x: Option<u32>| x.map(|x| x.to_string()).unwrap_or_else(|| "any".into());
            bad(err, "resolution", format!("{}x{}", v.width, v.height), format!("{}x{}", any(spec.width), any(spec.height)));
        }
        if !spec.frame_rates.is_empty() {
            let label = frame_rate_label(v);
            if !label.is_some_and(|l| spec.frame_rates.iter().any(|r| r == l)) {
                bad(err, "frame rate", format!("{} fps", if v.r_frame_rate.is_empty() { &v.frame_rate_raw } else { &v.r_frame_rate }), list(&spec.frame_rates));
            }
        }
        if !spec.scan.is_empty() {
            let want = spec.scan.iter().map(|s| s.label()).collect::<Vec<_>>().join(" or ");
            match Scan::of(&v.field_order) {
                Some(s) if spec.scan.contains(&s) => {}
                Some(s) => bad(err, "scan", s.label().to_string(), want),
                None => bad(Severity::Warning, "scan", "not declared by the file".into(), want),
            }
        }
        if !spec.video_codecs.is_empty() && !spec.video_codecs.iter().any(|id| codec_matches(id, v)) {
            let want: Vec<String> = spec.video_codecs.iter().map(|id| VIDEO_CODECS.iter().find(|c| c.0 == id).map(|c| c.1.to_string()).unwrap_or_else(|| id.clone())).collect();
            bad(err, "video codec", format!("{} {}", v.codec, v.profile).trim().to_string(), list(&want));
        }
        if let (Some(want), Some(got)) = (spec.video_bit_depth, crate::probe::bit_depth_from_pix_fmt(&v.pix_fmt)) {
            if want != got {
                bad(err, "video bit depth", format!("{got} bits"), format!("{want} bits"));
            }
        }
        if !spec.chroma.is_empty() {
            if let Some(c) = chroma_of(&v.pix_fmt) {
                if !spec.chroma.iter().any(|x| x == c) {
                    bad(err, "chroma subsampling", c.to_string(), list(&spec.chroma));
                }
            }
        }
        if !spec.colors.is_empty() {
            let declared: Vec<(&str, &str)> = [("primaries", v.color_primaries.as_str()), ("transfer", v.color_transfer.as_str()), ("matrix", v.color_space.as_str())]
                .into_iter()
                .filter(|(_, x)| !x.is_empty() && *x != "unknown")
                .collect();
            if declared.is_empty() {
                bad(Severity::Warning, "colour space", "not declared by the file".into(), list(&spec.colors));
            }
            for (what, val) in declared {
                if !color_of(val).is_some_and(|c| spec.colors.iter().any(|x| x == c)) {
                    bad(err, &format!("colour {what}"), val.to_string(), list(&spec.colors));
                }
            }
        }
        if let Some(want) = spec.range {
            let got = match v.color_range.as_str() {
                "tv" => Some(Range::Legal),
                "pc" => Some(Range::Full),
                _ => None,
            };
            if got.is_some_and(|g| g != want) {
                bad(err, "video range", format!("{:?}", got.unwrap()), format!("{want:?}"));
            }
        }
        if spec.video_mbps_min.is_some() || spec.video_mbps_max.is_some() {
            if let Some(mbps) = v.bit_rate.map(|b| b as f64 / 1e6).or(m.video_mbps) {
                if spec.video_mbps_min.is_some_and(|x| mbps < x) || spec.video_mbps_max.is_some_and(|x| mbps > x) {
                    let f = |x: Option<f64>| x.map(|x| format!("{x:.0}")).unwrap_or_else(|| "any".into());
                    bad(err, "video bitrate", format!("{mbps:.1} Mb/s"), format!("{} to {} Mb/s", f(spec.video_mbps_min), f(spec.video_mbps_max)));
                }
            }
        }
        if !spec.active_heights.is_empty() {
            if let Some(h) = m.active_height {
                if !spec.active_heights.iter().any(|a| (*a as i64 - h).abs() <= ACTIVE_HEIGHT_TOLERANCE) {
                    let want: Vec<String> = spec.active_heights.iter().map(|a| a.to_string()).collect();
                    bad(err, "active picture height", format!("{h} lines"), format!("{} lines, ±{ACTIVE_HEIGHT_TOLERANCE}", want.join(", ")));
                }
            }
        }
    } else if spec.width.is_some() || !spec.video_codecs.is_empty() {
        bad(err, "video", "no video stream".into(), "one video stream".into());
    }

    if let Some(n) = spec.audio_tracks {
        if info.audio.len() as u32 != n {
            bad(err, "audio tracks", info.audio.len().to_string(), n.to_string());
        }
    }
    // Un écart audio est signalé une fois, avec les pistes concernées.
    let mut audio = |what: &str, want: String, f: &dyn Fn(&AudioStream) -> Option<String>| {
        let off: Vec<(usize, String)> = info.audio.iter().enumerate().filter_map(|(i, a)| f(a).map(|x| (i + 1, x))).collect();
        if let Some((_, found)) = off.first() {
            let tracks: Vec<String> = off.iter().map(|(i, _)| i.to_string()).collect();
            bad(err, what, format!("{found} on track {}", tracks.join(", ")), want);
        }
    };
    if let Some(n) = spec.audio_channels_per_track {
        audio("audio channels per track", n.to_string(), &|a| (a.channels != n).then(|| a.channels.to_string()));
    }
    if !spec.audio_codecs.is_empty() {
        let want: Vec<String> = spec.audio_codecs.iter().map(|id| AUDIO_CODECS.iter().find(|c| c.0 == id).map(|c| c.1.to_string()).unwrap_or_else(|| id.clone())).collect();
        audio("audio codec", list(&want), &|a| (!spec.audio_codecs.iter().any(|id| audio_codec_matches(id, a))).then(|| a.codec.clone()));
    }
    if let Some(r) = spec.audio_sample_rate {
        audio("audio sample rate", format!("{r} Hz"), &|a| (a.sample_rate != r).then(|| format!("{} Hz", a.sample_rate)));
    }
    if let Some(b) = spec.audio_bit_depth {
        audio("audio bit depth", format!("{b} bits"), &|a| audio_bits(a).filter(|x| *x != b).map(|x| format!("{x} bits")));
    }

    if let Some(want) = &spec.start_tc {
        let norm = |t: &str| t.replace(';', ":");
        match &info.start_tc {
            Some(tc) if norm(tc) == norm(want) => {}
            Some(tc) => bad(err, "start timecode", tc.clone(), want.clone()),
            None => bad(err, "start timecode", "none".into(), want.clone()),
        }
    }
    if spec.duration_min_s.is_some_and(|x| info.duration_s < x) || spec.duration_max_s.is_some_and(|x| info.duration_s > x) {
        let f = |x: Option<f64>| x.map(|x| format!("{x:.0} s")).unwrap_or_else(|| "any".into());
        bad(err, "duration", format!("{:.1} s", info.duration_s), format!("{} to {}", f(spec.duration_min_s), f(spec.duration_max_s)));
    }
    if spec.program_on_hour {
        if let Some(msg) = program_start(info, m, ctx) {
            bad(Severity::Warning, "programme start", msg, "first programme frame on a round hour".into());
        }
    }
    ev
}

/// Vérifie que le programme démarre sur une heure ronde : la première heure ronde du fichier
/// doit être sa première image, ou une image non noire qui suit du noir (fin de l'amorce).
fn program_start(info: &MediaInfo, m: &Measured, ctx: &TcCtx) -> Option<String> {
    info.start_tc.as_ref()?;
    let hour = ctx.base.fps as i64 * 3600;
    let hour = if ctx.base.drop { ctx.base.parse("01:00:00;00").unwrap_or(hour) } else { hour };
    if hour <= 0 || m.frames <= 0 {
        return None;
    }
    // Première image du fichier qui tombe sur une heure ronde.
    let k = (hour - ctx.start.rem_euclid(hour)) % hour;
    if k >= m.frames {
        return Some(format!("no round hour between {} and {}", ctx.tc(0), ctx.tc(m.frames - 1)));
    }
    if k == 0 {
        return None;
    }
    const DARK: f64 = 20.0;
    match ((m.luma)(k - 1), (m.luma)(k)) {
        (Some(before), Some(at)) if before < DARK && at >= DARK => None,
        (Some(_), Some(_)) => Some(format!("picture at {} is not the first frame after black", ctx.tc(k))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timecode::TcBase;

    fn pad_file() -> MediaInfo {
        let v = VideoStream {
            codec: "mpeg2video".into(),
            profile: "4:2:2".into(),
            width: 1920,
            height: 1080,
            pix_fmt: "yuv422p".into(),
            frame_rate: 25.0,
            frame_rate_raw: "25/1".into(),
            r_frame_rate: "25/1".into(),
            field_order: "tt".into(),
            color_primaries: "bt709".into(),
            color_transfer: "bt709".into(),
            color_space: "bt709".into(),
            bit_rate: Some(50_000_000),
            ..Default::default()
        };
        let a = AudioStream { codec: "pcm_s24le".into(), sample_rate: 48000, channels: 1, bit_depth: Some(24), ..Default::default() };
        MediaInfo { path: "/x/prog.mxf".into(), container: "mxf".into(), duration_s: 3000.0, start_tc: Some("10:00:00:00".into()), video: vec![v], audio: vec![a; 8], ..Default::default() }
    }

    /// Spec du preset PAD France livré dans `presets/`.
    fn pad_france() -> DeliverySpec {
        crate::preset::Preset::from_json(include_str!("../../../presets/PAD_France_CST-RT-040.json")).unwrap().profile.spec.unwrap()
    }

    fn run(spec: &DeliverySpec, info: &MediaInfo) -> Vec<String> {
        let ctx = TcCtx { base: TcBase { fps: 25, drop: false }, start: info.tc_origin().1, rate: 25.0 };
        let m = Measured { video_mbps: None, active_height: Some(1080), luma: &|_| Some(100.0), frames: 75000 };
        check(spec, info, &m, &ctx).into_iter().map(|e| e.label).collect()
    }

    #[test]
    fn fichier_pad_conforme() {
        assert_eq!(run(&pad_france(), &pad_file()), Vec::<String>::new());
    }

    #[test]
    fn ecarts_signales_un_par_un() {
        let mut f = pad_file();
        f.path = "/x/prog.mov".into();
        f.container = "mov,mp4,m4a,3gp,3g2,mj2".into();
        f.video[0].r_frame_rate = "30000/1001".into();
        f.video[0].frame_rate_raw = "30000/1001".into();
        f.video[0].field_order = "progressive".into();
        f.audio.truncate(2);
        f.audio[1].sample_rate = 44100;
        let got = run(&pad_france(), &f);
        for want in ["Spec: container", "Spec: frame rate", "Spec: scan", "Spec: audio tracks", "Spec: audio sample rate"] {
            assert!(got.iter().any(|g| g == want), "{want} manquant dans {got:?}");
        }
    }

    #[test]
    fn cadence_exacte_sans_tolerance() {
        let mut spec = DeliverySpec { frame_rates: vec!["29.97".into()], ..Default::default() };
        let mut f = pad_file();
        f.video[0].r_frame_rate = "30000/1001".into();
        assert!(run(&spec, &f).is_empty());
        // 2997/100 n'est pas 30000/1001.
        f.video[0].r_frame_rate = "2997/100".into();
        f.video[0].frame_rate_raw = "2997/100".into();
        assert_eq!(run(&spec, &f), vec!["Spec: frame rate"]);
        spec.frame_rates = vec!["30".into()];
        f.video[0].r_frame_rate = "60/2".into();
        assert!(run(&spec, &f).is_empty());
    }

    #[test]
    fn champ_vide_non_verifie() {
        let mut f = pad_file();
        f.video[0].width = 3840;
        f.audio.clear();
        assert!(run(&DeliverySpec::default(), &f).is_empty());
    }

    #[test]
    fn hauteur_utile() {
        let spec = DeliverySpec { active_heights: vec![1080, 818], ..Default::default() };
        let ctx = TcCtx { base: TcBase { fps: 25, drop: false }, start: 0, rate: 25.0 };
        let labels = |h: i64| check(&spec, &pad_file(), &Measured { video_mbps: None, active_height: Some(h), luma: &|_| None, frames: 10 }, &ctx).len();
        assert_eq!((labels(1080), labels(816), labels(822), labels(900)), (0, 0, 0, 1));
    }

    #[test]
    fn programme_sur_heure_ronde() {
        let spec = DeliverySpec { program_on_hour: true, ..Default::default() };
        let mut f = pad_file();
        // Amorce de 10 s : le programme démarre à l'image 250, sur 10:00:00:00.
        f.start_tc = Some("09:59:50:00".into());
        let ctx = TcCtx { base: TcBase { fps: 25, drop: false }, start: f.tc_origin().1, rate: 25.0 };
        let go = |luma: &dyn Fn(i64) -> Option<f64>, frames| check(&spec, &f, &Measured { video_mbps: None, active_height: None, luma, frames }, &ctx).len();
        assert_eq!(go(&|k| Some(if k < 250 { 2.0 } else { 90.0 }), 5000), 0);
        // Image déjà présente avant l'heure ronde : avertissement.
        assert_eq!(go(&|_| Some(90.0), 5000), 1);
        // Fichier trop court pour atteindre l'heure ronde.
        assert_eq!(go(&|_| Some(90.0), 100), 1);
    }

    #[test]
    fn json_aller_retour_et_champs_inconnus() {
        let s = pad_france();
        assert_eq!(DeliverySpec::from_json(&s.to_json()).unwrap(), s);
        // Un fichier écrit par une version plus ancienne (champs manquants) reste lisible.
        assert_eq!(DeliverySpec::from_json("{\"name\":\"x\"}").unwrap().name, "x");
    }
}
