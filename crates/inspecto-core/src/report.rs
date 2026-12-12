//! Rapport : vignettes des événements, export JSON, CSV et HTML autonome.
//!
//! Le HTML embarque ses vignettes (JPEG en base64) : un seul fichier à ouvrir ou à envoyer.
//! Attention : il contient donc des images des rushes analysés.

use crate::analyze::{FileReport, Verdict};
use crate::event::Severity;
use crate::profile::{self, ProfileKind};
use crate::tools::Tools;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::Path;

/// Nombre maximal de vignettes par fichier (au-delà, le rapport devient lourd).
pub const MAX_THUMBS: usize = 150;

pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len() * 4 / 3 + 4);
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    s
}

/// Extrait l'image `frame` en JPEG de 320 px de large.
pub fn thumbnail(tools: &Tools, path: &Path, stream: u32, frame: i64, rate: f64, ctl: &crate::control::Control) -> Option<Vec<u8>> {
    use std::io::Read;
    // FFmpeg écarte les images dont l'horodatage précède -ss : on vise un peu avant l'image voulue.
    // Lecture comme le lecteur de l'interface (rotation d'affichage appliquée), pas comme l'analyse.
    let t = ((frame.max(0) as f64 - 0.25) / rate.max(1.0)).max(0.0);
    let mut child = crate::tools::command(&tools.ffmpeg)
        .args(["-hide_banner", "-nostdin", "-v", "error", "-ss", &format!("{t:.4}"), "-i"])
        .arg(path)
        .args(["-map", &format!("0:{stream}"), "-frames:v", "1", "-vf", "scale=320:-2", "-q:v", "5", "-f", "image2pipe", "-vcodec", "mjpeg", "pipe:1"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = out.read_to_end(&mut b);
        b
    });
    // Délai maximal : un fichier réseau qui ne répond plus ne bloque pas l'enregistrement.
    let status = crate::tools::wait_or_kill_within(&mut child, ctl, Some(THUMB_TIMEOUT)).ok().flatten();
    let jpeg = reader.join().unwrap_or_default();
    (status?.success() && !jpeg.is_empty()).then_some(jpeg)
}

/// Durée maximale d'extraction d'une vignette.
const THUMB_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Ajoute les vignettes des événements de tous les rapports. Plusieurs FFmpeg tournent en même
/// temps (une extraction est surtout de l'attente : ouverture du fichier, recherche de l'image
/// clé, décodage jusqu'à l'image voulue). `progress(faites, total)` est appelé après chaque
/// vignette. S'arrête si `ctl` est annulé.
pub fn add_thumbnails(tools: &Tools, reports: &mut [FileReport], ctl: &crate::control::Control, progress: &(dyn Fn(usize, usize) + Sync)) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    // (rapport, événement, fichier, flux, image, cadence)
    let mut jobs = Vec::new();
    for (ri, r) in reports.iter().enumerate() {
        let Some((stream, rate)) = r.media.as_ref().and_then(|m| m.main_video()).map(|v| (v.index, v.frame_rate)) else { continue };
        for (ei, e) in r.events.iter().enumerate().filter(|(_, e)| e.start_frame >= 0).take(MAX_THUMBS) {
            // Un événement regroupé montre sa première occurrence.
            let (a, b) = e.occurrences.first().copied().unwrap_or((e.start_frame, e.end_frame));
            jobs.push((ri, ei, r.path.clone(), stream, (a + b) / 2, rate));
        }
    }
    let total = jobs.len();
    let results = std::sync::Mutex::new(Vec::with_capacity(total));
    let (next, done) = (AtomicUsize::new(0), AtomicUsize::new(0));
    // Chaque FFmpeg décode lui-même sur plusieurs cœurs : la moitié des cœurs en extractions.
    let par = (crate::frames::workers() / 2).clamp(2, 6).min(total.max(1));
    std::thread::scope(|s| {
        for _ in 0..par {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= total || ctl.cancelled() {
                    return;
                }
                let (ri, ei, path, stream, frame, rate) = &jobs[i];
                let jpeg = thumbnail(tools, Path::new(path), *stream, *frame, *rate, ctl).map(|j| base64(&j));
                results.lock().unwrap().push((*ri, *ei, jpeg));
                progress(done.fetch_add(1, Ordering::Relaxed) + 1, total);
            });
        }
    });
    for (ri, ei, jpeg) in results.into_inner().unwrap() {
        reports[ri].events[ei].thumbnail = jpeg;
    }
}

pub fn to_json(reports: &[FileReport]) -> String {
    serde_json::to_string_pretty(&serde_json::json!({
        "inspecto": crate::VERSION,
        "generated": now_iso(),
        "files": reports,
    }))
    .unwrap_or_default()
}

/// Champ CSV. Un texte qui commence par « = + - @ » serait lu comme une formule par un
/// tableur : il est précédé d'une apostrophe. Les champs à caractères spéciaux sont entre
/// guillemets.
fn csv_field(s: &str) -> String {
    let formula = s.starts_with(['=', '+', '-', '@', '\t', '\r']);
    let s = if formula { format!("'{s}") } else { s.to_string() };
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

pub fn to_csv(reports: &[FileReport]) -> String {
    let mut s = String::from("file,verdict,id,severity,check,tc_in,tc_out,start_frame,end_frame,label,detail,experimental,ignored\n");
    for r in reports {
        if r.events.is_empty() {
            let _ = writeln!(s, "{},{:?},,,,,,,,{},,,", csv_field(&r.name), r.verdict, csv_field(r.error.as_deref().unwrap_or("")));
        }
        for e in &r.events {
            let _ = writeln!(
                s,
                "{},{:?},{},{:?},{},{},{},{},{},{},{},{},{}",
                csv_field(&r.name),
                r.verdict,
                e.id,
                e.severity,
                csv_field(&e.check),
                csv_field(&e.tc_in),
                csv_field(&e.tc_out),
                e.start_frame,
                e.end_frame,
                csv_field(&e.label),
                csv_field(&e.detail),
                e.experimental,
                e.ignored
            );
        }
    }
    s
}

/// Date et heure UTC au format ISO, sans dépendance externe.
pub fn now_iso() -> String {
    let (y, m, d, h, mi) = utc_now();
    format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02} UTC")
}

/// Nom de rapport par défaut : fichier analysé (le premier, « +N » pour un lot) et date et heure
/// UTC de l'analyse, ex. `inspecto_TheHive_20261208-1430`.
pub fn default_stem(reports: &[FileReport]) -> String {
    let (y, m, d, h, mi) = utc_now();
    let first = reports.first().map(|r| std::path::Path::new(&r.name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()).unwrap_or_default();
    // Caractères refusés par Windows ou gênants dans un nom de fichier : remplacés.
    let clean: String = first.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let more = if reports.len() > 1 { format!("+{}", reports.len() - 1) } else { String::new() };
    format!("inspecto_{clean}{more}_{y:04}{m:02}{d:02}-{h:02}{mi:02}")
}

fn utc_now() -> (i64, i64, i64, i64, i64) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    // Algorithme « days from civil » inversé (Howard Hinnant).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d, rem / 3600, rem % 3600 / 60)
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

pub fn verdict_label(v: Verdict) -> (&'static str, &'static str) {
    match v {
        Verdict::Ok => ("OK", "green"),
        Verdict::Check => ("CHECK", "orange"),
        Verdict::Problem => ("PROBLEM", "red"),
        Verdict::Failed => ("FAILED", "red"),
    }
}

fn sev_label(s: Severity) -> (&'static str, &'static str) {
    match s {
        Severity::Info => ("INFO", "blue"),
        Severity::Warning => ("WARNING", "orange"),
        Severity::Error => ("ERROR", "red"),
    }
}

fn sparkline(values: &[f64]) -> String {
    if values.len() < 2 {
        return String::new();
    }
    let max = values.iter().cloned().fold(0.0, f64::max).max(1e-6);
    let (w, h) = (600.0, 48.0);
    let pts: Vec<String> = values
        .iter()
        .enumerate()
        .map(|(i, v)| format!("{:.1},{:.1}", i as f64 / (values.len() - 1) as f64 * w, h - v / max * (h - 4.0)))
        .collect();
    format!(
        "<svg class=\"spark\" viewBox=\"0 0 {w} {h}\" preserveAspectRatio=\"none\" role=\"img\" aria-label=\"Video bitrate per second\"><polyline fill=\"none\" stroke=\"#4d90f0\" stroke-width=\"1.5\" points=\"{}\"/></svg>",
        pts.join(" ")
    )
}

const CSS: &str = r#"
:root{--page:#0a0b0e;--card:#14161c;--ins:#0e1014;--raise:#1b1d24;--text:#e8eaf0;--text2:#aeb3bd;--text3:#8b909b;--text4:#6f757f;
--green:#35c98b;--red:#f2555a;--blue:#4d90f0;--orange:#f2a03d;--accent:#5936d8}
*{box-sizing:border-box}
body{margin:0;background:var(--page);color:var(--text);font:12.5px/1.5 -apple-system,"SF Pro Display","Segoe UI Variable Text","Segoe UI",system-ui,sans-serif;padding:24px}
.mono{font-family:"SF Mono","Cascadia Mono",ui-monospace,Menlo,Consolas,monospace}
h1{font:600 26px Poppins,-apple-system,"Segoe UI",sans-serif;margin:0;color:var(--text)}
h2{font-size:18px;font-weight:600;margin:0 0 4px}
.sub{color:var(--text3);font-size:11.5px}
.card{background:var(--card);border-radius:14px;padding:16px;margin-top:12px}
.ins{background:var(--ins);border-radius:11px;padding:10px 12px}
.label{font-size:10px;font-weight:700;letter-spacing:.14em;text-transform:uppercase;color:var(--text3);height:12px;line-height:12px;margin:12px 0 6px}
.badge{font-size:9px;font-weight:700;letter-spacing:.06em;padding:2px 6px;border-radius:4px;white-space:nowrap;display:inline-block}
.green{color:var(--green);background:rgba(53,201,139,.15)}.red{color:var(--red);background:rgba(242,85,90,.15)}
.orange{color:var(--orange);background:rgba(242,160,61,.15)}.blue{color:var(--blue);background:rgba(77,144,240,.15)}
.grey{color:var(--text3);background:rgba(139,144,155,.15)}tr.ignored{opacity:.45}
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(180px,1fr));gap:12px}
.k{color:var(--text3);font-size:11.5px}.v{font-size:12.5px}
table{width:100%;border-collapse:separate;border-spacing:0 6px}
td,th{padding:8px 10px;text-align:left;vertical-align:middle}
th{font-size:10px;font-weight:700;letter-spacing:.14em;text-transform:uppercase;color:var(--text3)}
tbody tr td{background:var(--ins)}tbody tr td:first-child{border-radius:11px 0 0 11px}tbody tr td:last-child{border-radius:0 11px 11px 0}
img.th{width:160px;border-radius:8px;display:block}
.detail{color:var(--text2);font-size:11.5px}
.spark{width:100%;height:48px;display:block}
a{color:var(--blue)}
"#;

pub fn to_html(reports: &[FileReport]) -> String {
    let profile = reports.first().map(|r| r.profile).unwrap_or(ProfileKind::Rushes);
    let mut h = String::new();
    let _ = write!(
        h,
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>inspecto report</title><style>{CSS}</style></head><body>"
    );
    let _ = write!(
        h,
        "<h1>inspecto</h1><div class=\"sub\">QC report &middot; profile {:?} &middot; {} &middot; inspecto {}</div>",
        profile,
        now_iso(),
        crate::VERSION
    );
    // Résumé.
    let _ = write!(h, "<div class=\"card\"><div class=\"label\">Summary</div><table><thead><tr><th>File</th><th>Verdict</th><th>Errors</th><th>Warnings</th><th>Info</th><th>Duration</th><th>Format</th></tr></thead><tbody>");
    for (i, r) in reports.iter().enumerate() {
        let (vl, vc) = verdict_label(r.verdict);
        let fmt = r
            .media
            .as_ref()
            .and_then(|m| m.main_video().map(|v| format!("{} {} {}x{} {:.3} fps", v.codec, v.profile, v.width, v.height, v.frame_rate)))
            .unwrap_or_default();
        let dur = r.media.as_ref().map(|m| format!("{:.1} s", m.duration_s)).unwrap_or_default();
        let _ = write!(
            h,
            "<tr><td><a href=\"#f{i}\">{}</a></td><td><span class=\"badge {vc}\">{vl}</span></td><td class=\"mono\">{}</td><td class=\"mono\">{}</td><td class=\"mono\">{}</td><td class=\"mono\">{dur}</td><td class=\"mono\">{}</td></tr>",
            esc(&r.name),
            r.count(Severity::Error),
            r.count(Severity::Warning),
            r.count(Severity::Info),
            esc(&fmt)
        );
    }
    h.push_str("</tbody></table></div>");

    for (i, r) in reports.iter().enumerate() {
        let (vl, vc) = verdict_label(r.verdict);
        let _ = write!(h, "<div class=\"card\" id=\"f{i}\"><h2>{} <span class=\"badge {vc}\">{vl}</span></h2><div class=\"sub mono\">{}</div>", esc(&r.name), esc(&r.path));
        if let Some(err) = &r.error {
            let _ = write!(h, "<div class=\"ins\" style=\"margin-top:12px\"><span class=\"badge red\">FAILED</span> {}</div></div>", esc(err));
            continue;
        }
        if let Some(sp) = &r.spec {
            let (l, c) = if sp.compliant { ("COMPLIANT", "green") } else { ("NOT COMPLIANT", "red") };
            let _ = write!(h, "<div class=\"ins\" style=\"margin-top:12px\"><span class=\"badge {c}\">{l}</span> Delivery spec: {} <span class=\"sub\">{}</span></div>", esc(&sp.name), esc(&sp.source));
        }
        if let Some(m) = &r.media {
            h.push_str("<div class=\"label\">Media</div><div class=\"grid\">");
            let mut kv = |k: &str, v: String| {
                if !v.is_empty() {
                    let _ = write!(h, "<div class=\"ins\"><div class=\"k\">{k}</div><div class=\"v mono\">{}</div></div>", esc(&v));
                }
            };
            kv("Container", m.container.clone());
            kv("Duration", format!("{:.2} s", m.duration_s));
            kv("Start TC", m.start_tc.clone().unwrap_or_else(|| "none".into()));
            kv("Size", format!("{:.1} MB", m.size_bytes as f64 / 1e6));
            if let Some(v) = m.main_video() {
                kv("Video", format!("{} {}", v.codec, v.profile));
                kv("Resolution", format!("{}x{} ({})", v.width, v.height, v.dar));
                kv("Frame rate", format!("{:.3} fps", v.frame_rate));
                kv("Pixel format", format!("{} ({} bit)", v.pix_fmt, v.bit_depth.unwrap_or(8)));
                kv("Colour", format!("{} / {} / {}, {} range", v.color_primaries, v.color_transfer, v.color_space, v.color_range));
                kv("Scan", v.field_order.clone());
            }
            if let Some(s) = &r.stream {
                kv("Video bitrate", format!("{:.1} Mb/s avg, {:.1} max", s.video_mbps_avg, s.video_mbps_max));
                if !s.intra_only {
                    kv("Frame types", format!("I {} P {} B {}, GOP {:.1}", s.frames_i, s.frames_p, s.frames_b, s.gop_avg.unwrap_or(0.0)));
                }
            }
            if let Some(s) = &r.stats {
                kv("Luma (8-bit scale)", format!("{:.0} to {:.0}, mean {:.0}", s.y_min, s.y_max, s.y_avg));
                kv("Out of range max", format!("{:.2} %", s.brng_max_percent));
                kv("Gamut over / under max", format!("{:.2} % / {:.2} %", s.gamut_over_max_percent, s.gamut_under_max_percent));
                if let Some(a) = &s.active_area {
                    kv("Active picture", a.clone());
                }
            }
            if let Some(sh) = r.sharpness {
                kv("Sharpness score", format!("{sh:.3}"));
            }
            if let Some(c) = &r.compare {
                kv("vs source", format!("PSNR {:.1} dB (min {:.1}), SSIM {:.4}", c.psnr_y_avg, c.psnr_y_min, c.ssim_avg));
            }
            if let Some(z) = &r.part {
                kv("Part analysed", format!("{} to {} (nothing checked outside)", z.tc_in, z.tc_out));
            }
            if let Some(z) = &r.range {
                kv("Analysis range", format!("{} to {} (issues outside left out)", z.tc_in, z.tc_out));
            }
            kv("Analysis time", format!("{:.1} s", r.seconds));
            h.push_str("</div>");
            if let Some(s) = &r.stream {
                let _ = write!(h, "<div class=\"label\">Video bitrate per second</div><div class=\"ins\">{}</div>", sparkline(&s.video_mbps_per_second));
            }
            if !r.timings.is_empty() {
                h.push_str("<div class=\"label\">Analysis time per step</div><table><thead><tr><th>Step</th><th>Time</th><th>Detail</th></tr></thead><tbody>");
                for t in &r.timings {
                    let _ = write!(h, "<tr><td>{}</td><td class=\"mono\">{:.1} s</td><td>{}</td></tr>", esc(&t.step), t.seconds, esc(&t.detail));
                }
                h.push_str("</tbody></table>");
            }
            if !m.audio.is_empty() {
                h.push_str("<div class=\"label\">Audio</div><table><thead><tr><th>Track</th><th>Format</th><th>Peak</th><th>RMS</th><th>Clipped</th><th>Loudness</th></tr></thead><tbody>");
                for (k, a) in m.audio.iter().enumerate() {
                    let chans: Vec<_> = r.audio.iter().filter(|c| c.stream == a.index).collect();
                    let peak = chans.iter().map(|c| c.peak_dbfs).fold(-200.0, f64::max);
                    let rms = chans.iter().map(|c| c.rms_dbfs).fold(-200.0, f64::max);
                    let clip: u64 = chans.iter().map(|c| c.clipped_samples).sum();
                    let loud = r
                        .loudness
                        .iter()
                        .find(|l| l.covers(k + 1))
                        .map(|l| format!("{:.1} LUFS, TP {:.1} dBTP{}", l.integrated_lufs, l.true_peak_dbtp, if l.tracks.contains('-') { format!(" (tracks {})", l.tracks) } else { String::new() }))
                        .unwrap_or_default();
                    let lvl = |x: f64| if chans.is_empty() { String::new() } else if x <= -199.0 { "silent".into() } else { format!("{x:.1} dBFS") };
                    let _ = write!(
                        h,
                        "<tr><td class=\"mono\">{}</td><td class=\"mono\">{} {} Hz {} ch {}</td><td class=\"mono\">{}</td><td class=\"mono\">{}</td><td class=\"mono\">{}</td><td class=\"mono\">{}</td></tr>",
                        k + 1,
                        esc(&a.codec),
                        a.sample_rate,
                        a.channels,
                        esc(&a.channel_layout),
                        lvl(peak),
                        lvl(rms),
                        if chans.is_empty() { String::new() } else { clip.to_string() },
                        loud
                    );
                }
                h.push_str("</tbody></table>");
            }
        }
        h.push_str("<div class=\"label\">Events</div>");
        if r.events.is_empty() {
            h.push_str("<div class=\"ins\"><span class=\"badge green\">OK</span> Nothing to report for the selected checks.</div>");
        } else {
            h.push_str("<table><thead><tr><th>#</th><th>Frame</th><th>TC</th><th>Level</th><th>Issue</th></tr></thead><tbody>");
            for e in &r.events {
                let (sl, sc) = sev_label(e.severity);
                let img = e.thumbnail.as_ref().map(|b| format!("<img class=\"th\" alt=\"\" src=\"data:image/jpeg;base64,{b}\">")).unwrap_or_default();
                let tc = if e.start_frame < 0 {
                    if e.tc_in.is_empty() { "whole file".to_string() } else { esc(&e.tc_in) }
                } else if e.tc_in == e.tc_out {
                    esc(&e.tc_in)
                } else {
                    format!("{}<br>{}", esc(&e.tc_in), esc(&e.tc_out))
                };
                let exp = if e.experimental { " <span class=\"badge blue\">EXPERIMENTAL</span>" } else { "" };
                let check = profile::def(profile::check_of(&e.check)).map(|d| d.label).unwrap_or("");
                // Un événement ignoré (faux positif) reste listé, grisé, hors verdict.
                let (row, ign) = if e.ignored { (" class=\"ignored\"", " <span class=\"badge grey\">IGNORED</span>") } else { ("", "") };
                let _ = write!(
                    h,
                    "<tr{row}><td class=\"mono\">{}</td><td>{img}</td><td class=\"mono\">{tc}</td><td><span class=\"badge {sc}\">{sl}</span></td><td>{}{exp}{ign}<div class=\"detail\">{}</div><div class=\"sub\">{}</div></td></tr>",
                    e.id,
                    esc(&e.label),
                    esc(&e.detail),
                    esc(check)
                );
            }
            h.push_str("</tbody></table>");
        }
        h.push_str("</div>");
    }
    h.push_str("<div class=\"sub\" style=\"margin-top:16px\">Experimental checks are indicative: confirm by eye. This report contains images of the analysed media.</div></body></html>");
    h
}

/// Formats du rapport à écrire.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Formats {
    pub html: bool,
    pub json: bool,
    pub csv: bool,
    pub pdf: bool,
}

impl Default for Formats {
    fn default() -> Self {
        Formats { html: true, json: true, csv: true, pdf: false }
    }
}

/// Nom de rapport libre dans `dir` : `stem`, ou `stem 2`, `stem 3`… si un rapport de ce nom
/// existe déjà dans l'un des formats demandés (un second lot n'écrase pas le premier).
pub fn free_stem(dir: &Path, stem: &str, f: Formats) -> String {
    let exts: Vec<&str> = [(f.html, "html"), (f.json, "json"), (f.csv, "csv"), (f.pdf, "pdf")].into_iter().filter(|x| x.0).map(|x| x.1).collect();
    let taken = |s: &str| exts.iter().any(|e| dir.join(format!("{s}.{e}")).exists());
    if !taken(stem) {
        return stem.to_string();
    }
    (2..10_000).map(|n| format!("{stem} {n}")).find(|s| !taken(s)).unwrap_or_else(|| stem.to_string())
}

/// Écrit les formats demandés dans `dir` (`<stem>.html`, `.json`, `.csv`, `.pdf`). Renvoie les
/// chemins écrits, dans cet ordre.
pub fn write_all(reports: &[FileReport], dir: &Path, stem: &str, f: Formats) -> anyhow::Result<Vec<std::path::PathBuf>> {
    std::fs::create_dir_all(dir)?;
    let mut written = Vec::new();
    let mut put = |ext: &str, data: Vec<u8>| -> anyhow::Result<()> {
        let p = dir.join(format!("{stem}.{ext}"));
        std::fs::write(&p, data)?;
        written.push(p);
        Ok(())
    };
    if f.html {
        put("html", to_html(reports).into_bytes())?;
    }
    if f.json {
        put("json", to_json(reports).into_bytes())?;
    }
    if f.csv {
        put("csv", to_csv(reports).into_bytes())?;
    }
    if f.pdf {
        put("pdf", crate::pdf::to_pdf(reports)?)?;
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_reference() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }

    #[test]
    fn champ_csv_echappe() {
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("x"), "x");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_field("a\rb"), "\"a\rb\"");
    }

    #[test]
    fn formule_csv_neutralisee() {
        assert_eq!(csv_field("=1+1.mp4"), "'=1+1.mp4");
        assert_eq!(csv_field("@SUM(A1)"), "'@SUM(A1)");
        assert_eq!(csv_field("-2,5"), "\"'-2,5\"");
    }

    fn report_with(tc: &str, name: &str) -> FileReport {
        let ctx = crate::event::TcCtx { base: crate::timecode::TcBase { fps: 25, drop: false }, start: 0, rate: 25.0 };
        let mut r = FileReport::failed(Path::new(name), ProfileKind::Master, String::new());
        r.error = None;
        let mut e = ctx.whole("timecode", Severity::Warning, "Same start timecode", "also: x");
        e.tc_in = tc.to_string();
        r.events = vec![e];
        r
    }

    #[test]
    fn html_echappe_le_timecode_et_le_nom() {
        let h = to_html(&[report_with("<img src=x onerror=alert(1)>", "<b>.mov")]);
        assert!(!h.contains("<img src=x") && !h.contains("<b>.mov"));
        assert!(h.contains("&lt;img src=x onerror=alert(1)&gt;"));
    }

    #[test]
    fn csv_garde_ses_colonnes_avec_un_timecode_hostile() {
        let csv = to_csv(&[report_with("x>,=1+1", "a.mov")]);
        let row = csv.lines().nth(1).unwrap();
        assert!(row.contains("\"x>,=1+1\""), "{row}");
    }

    #[test]
    fn nom_de_rapport_libre() {
        let dir = crate::tools::TempDir::new("test").unwrap();
        let f = Formats::default();
        assert_eq!(free_stem(&dir.0, "r", f), "r");
        std::fs::write(dir.0.join("r.csv"), "x").unwrap();
        assert_eq!(free_stem(&dir.0, "r", f), "r 2");
    }
}
