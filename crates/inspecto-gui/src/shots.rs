//! Vignettes des plans pour la piste « Shots » de la timeline.
//!
//! Une image par plan (au milieu du plan), extraite par FFmpeg en arrière-plan après l'analyse :
//! les vignettes apparaissent au fur et à mesure, la timeline reste utilisable pendant ce temps.

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use inspecto_core::tools::Tools;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Taille des vignettes extraites (16:9 ; une autre forme est ajustée dans ce cadre).
pub const THUMB_W: usize = 160;
pub const THUMB_H: usize = 90;

pub struct ShotThumbs {
    pub path: PathBuf,
    shots: Vec<(i64, i64)>,
    images: Arc<Mutex<Vec<Option<ColorImage>>>>,
    textures: Vec<Option<TextureHandle>>,
    stop: Arc<AtomicBool>,
}

impl Drop for ShotThumbs {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl ShotThumbs {
    /// Lance l'extraction des vignettes des plans `shots` (images relatives au début du fichier).
    pub fn start(tools: Tools, path: &Path, container: String, video_index: u32, rate: f64, shots: Vec<(i64, i64)>, ctx: egui::Context) -> ShotThumbs {
        let images = Arc::new(Mutex::new(vec![None; shots.len()]));
        let stop = Arc::new(AtomicBool::new(false));
        let (imgs, st, list, p) = (images.clone(), stop.clone(), shots.clone(), path.to_path_buf());
        std::thread::spawn(move || {
            for (i, (a, b)) in list.iter().enumerate() {
                if st.load(Ordering::Relaxed) {
                    return;
                }
                let t = ((a + b) / 2) as f64 / rate.max(1.0);
                if let Some(img) = grab(&tools, &p, &container, video_index, t, &st) {
                    imgs.lock().unwrap()[i] = Some(img);
                    ctx.request_repaint();
                }
            }
        });
        ShotThumbs { path: path.to_path_buf(), textures: vec![None; shots.len()], shots, images, stop }
    }

    pub fn shots(&self) -> &[(i64, i64)] {
        &self.shots
    }

    /// Textures prêtes (une par plan, `None` tant que la vignette n'est pas extraite).
    pub fn textures(&mut self, ctx: &egui::Context) -> Vec<Option<egui::TextureId>> {
        let mut imgs = self.images.lock().unwrap();
        for (i, slot) in imgs.iter_mut().enumerate() {
            if let Some(img) = slot.take() {
                self.textures[i] = Some(ctx.load_texture(format!("shot{i}"), img, TextureOptions::LINEAR));
            }
        }
        self.textures.iter().map(|t| t.as_ref().map(|t| t.id())).collect()
    }
}

/// Une image à `t` secondes, réduite et cadrée dans THUMB_W × THUMB_H. FFmpeg est arrêté si
/// l'extraction est abandonnée (`stop`) ou s'il ne répond pas en 15 s (volume réseau, fichier abîmé).
fn grab(tools: &Tools, path: &Path, container: &str, video_index: u32, t: f64, stop: &AtomicBool) -> Option<ColorImage> {
    let vf = format!("scale={THUMB_W}:{THUMB_H}:force_original_aspect_ratio=decrease,pad={THUMB_W}:{THUMB_H}:(ow-iw)/2:(oh-ih)/2,format=rgba");
    let mut child = inspecto_core::tools::command(&tools.ffmpeg)
        .args(["-hide_banner", "-nostdin", "-v", "error", "-ss", &format!("{t:.3}")])
        .args(inspecto_core::tools::input_opts(container, None))
        .arg("-i")
        .arg(inspecto_core::tools::absolute(path))
        .args(["-map", &format!("0:{video_index}"), "-frames:v", "1", "-vf", &vf, "-f", "rawvideo", "pipe:1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; THUMB_W * THUMB_H * 4];
        let _ = tx.send(out.read_exact(&mut buf).ok().map(|_| buf));
    });
    let started = std::time::Instant::now();
    let result = loop {
        match rx.recv_timeout(std::time::Duration::from_millis(100)) {
            Ok(r) => break r,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break None,
            Err(_) if stop.load(Ordering::Relaxed) || started.elapsed().as_secs() >= 15 => break None,
            Err(_) => {}
        }
    };
    if result.is_none() {
        let _ = child.kill();
    }
    let _ = child.wait();
    result.map(|buf| ColorImage::from_rgba_unmultiplied([THUMB_W, THUMB_H], &buf))
}
