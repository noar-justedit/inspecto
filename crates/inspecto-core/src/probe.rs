//! Infos du média via ffprobe : conteneur, flux vidéo et audio, timecode de départ.

use crate::timecode::TcBase;
use crate::tools::Tools;
use serde::Serialize;
use serde_json::Value;
use std::path::Path;

#[derive(Clone, Debug, Serialize, Default)]
pub struct VideoStream {
    pub index: u32,
    pub codec: String,
    pub profile: String,
    pub width: u32,
    pub height: u32,
    pub sar: String,
    pub dar: String,
    pub pix_fmt: String,
    pub bit_depth: Option<u32>,
    pub frame_rate: f64,
    pub frame_rate_raw: String,
    /// Cadence de base déclarée (`r_frame_rate`), telle quelle (ex. « 30000/1001 »).
    pub r_frame_rate: String,
    /// Durée du flux vidéo en secondes, si le conteneur la donne.
    pub duration_s: Option<f64>,
    pub nb_frames: Option<u64>,
    pub color_range: String,
    pub color_primaries: String,
    pub color_transfer: String,
    pub color_space: String,
    pub field_order: String,
    pub bit_rate: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct AudioStream {
    pub index: u32,
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u32,
    pub channel_layout: String,
    pub bit_depth: Option<u32>,
    pub bit_rate: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct MediaInfo {
    pub path: String,
    pub container: String,
    pub duration_s: f64,
    pub bit_rate: Option<u64>,
    pub size_bytes: u64,
    pub start_tc: Option<String>,
    pub video: Vec<VideoStream>,
    pub audio: Vec<AudioStream>,
}

impl MediaInfo {
    pub fn main_video(&self) -> Option<&VideoStream> {
        self.video.first()
    }

    /// Nom court du conteneur pour l'affichage et la spec : ffprobe donne une liste
    /// (« mov,mp4,m4a,3gp,3g2,mj2 ») ; l'extension du fichier tranche quand elle en fait partie.
    pub fn container_short(&self) -> String {
        let ext = Path::new(&self.path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let names: Vec<&str> = self.container.split(',').collect();
        if names.contains(&ext.as_str()) {
            return ext;
        }
        match names.first().copied().unwrap_or("") {
            "matroska" => "mkv".into(),
            "mpegts" => "ts".into(),
            n => n.to_string(),
        }
    }

    /// Base timecode du fichier, et numéro d'image absolu de la première image.
    pub fn tc_origin(&self) -> (TcBase, i64) {
        let rate = self.main_video().map(|v| v.frame_rate).unwrap_or(25.0);
        let drop = self.start_tc.as_deref().map(|t| t.contains(';')).unwrap_or(false);
        let base = TcBase::from_rate(rate, drop);
        let start = self
            .start_tc
            .as_deref()
            .and_then(|t| base.parse(t))
            .unwrap_or(0);
        (base, start)
    }
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

fn num<T: std::str::FromStr>(v: &Value, k: &str) -> Option<T> {
    match v.get(k)? {
        Value::String(x) => x.parse().ok(),
        Value::Number(n) => n.to_string().parse().ok(),
        _ => None,
    }
}

pub fn rational(r: &str) -> f64 {
    match r.split_once('/') {
        Some((a, b)) => {
            let (a, b): (f64, f64) = (a.parse().unwrap_or(0.0), b.parse().unwrap_or(1.0));
            if b == 0.0 {
                0.0
            } else {
                a / b
            }
        }
        None => r.parse().unwrap_or(0.0),
    }
}

pub fn bit_depth_from_pix_fmt(pf: &str) -> Option<u32> {
    for (tag, d) in [("16", 16), ("14", 14), ("12", 12), ("10", 10)] {
        if pf.contains(&format!("p{tag}")) || pf.ends_with(&format!("{tag}le")) || pf.ends_with(&format!("{tag}be")) {
            return Some(d);
        }
    }
    if pf.is_empty() {
        None
    } else {
        Some(8)
    }
}

pub fn probe(tools: &Tools, path: &Path) -> anyhow::Result<MediaInfo> {
    let out = crate::tools::command(&tools.ffprobe)
        .args(["-v", "error", "-show_format", "-show_streams", "-of", "json"])
        .arg(path)
        .output()
        .map_err(|e| anyhow::anyhow!("ffprobe could not be started: {} ({e})", tools.ffprobe.display()))?;
    if !out.status.success() {
        anyhow::bail!("ffprobe : {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let j: Value = serde_json::from_slice(&out.stdout)?;
    let fmt = &j["format"];
    let mut info = MediaInfo {
        path: path.display().to_string(),
        container: s(fmt, "format_name"),
        duration_s: num(fmt, "duration").unwrap_or(0.0),
        bit_rate: num(fmt, "bit_rate"),
        size_bytes: num(fmt, "size").unwrap_or(0),
        start_tc: fmt["tags"]["timecode"].as_str().map(String::from),
        ..Default::default()
    };
    for st in j["streams"].as_array().cloned().unwrap_or_default() {
        let tag_tc = st["tags"]["timecode"].as_str().map(String::from);
        if info.start_tc.is_none() {
            info.start_tc = tag_tc;
        }
        let index = num(&st, "index").unwrap_or(0);
        match st["codec_type"].as_str() {
            Some("video") => {
                // Les pochettes et vignettes intégrées ne sont pas des flux vidéo à analyser.
                if st["disposition"]["attached_pic"].as_i64() == Some(1) {
                    continue;
                }
                let pix_fmt = s(&st, "pix_fmt");
                let raw = s(&st, "bits_per_raw_sample");
                let fr = {
                    let r = s(&st, "avg_frame_rate");
                    if rational(&r) > 0.0 { r } else { s(&st, "r_frame_rate") }
                };
                info.video.push(VideoStream {
                    index,
                    codec: s(&st, "codec_name"),
                    profile: s(&st, "profile"),
                    width: num(&st, "width").unwrap_or(0),
                    height: num(&st, "height").unwrap_or(0),
                    sar: s(&st, "sample_aspect_ratio"),
                    dar: s(&st, "display_aspect_ratio"),
                    bit_depth: raw.parse().ok().or_else(|| bit_depth_from_pix_fmt(&pix_fmt)),
                    pix_fmt,
                    frame_rate: rational(&fr),
                    frame_rate_raw: fr,
                    r_frame_rate: s(&st, "r_frame_rate"),
                    duration_s: num::<f64>(&st, "duration").filter(|d| *d > 0.0),
                    nb_frames: num(&st, "nb_frames"),
                    color_range: s(&st, "color_range"),
                    color_primaries: s(&st, "color_primaries"),
                    color_transfer: s(&st, "color_transfer"),
                    color_space: s(&st, "color_space"),
                    field_order: s(&st, "field_order"),
                    bit_rate: num(&st, "bit_rate"),
                });
            }
            Some("audio") => info.audio.push(AudioStream {
                index,
                codec: s(&st, "codec_name"),
                sample_rate: num(&st, "sample_rate").unwrap_or(0),
                channels: num(&st, "channels").unwrap_or(0),
                channel_layout: s(&st, "channel_layout"),
                bit_depth: num::<u32>(&st, "bits_per_raw_sample")
                    .filter(|b| *b > 0)
                    .or_else(|| num::<u32>(&st, "bits_per_sample").filter(|b| *b > 0)),
                bit_rate: num(&st, "bit_rate"),
            }),
            _ => {}
        }
    }
    Ok(info)
}
