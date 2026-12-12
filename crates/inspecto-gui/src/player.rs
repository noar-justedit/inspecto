//! Lecteur intégré, sur le FFmpeg embarqué.
//!
//! - Lecture : FFmpeg décode un aperçu (1280 px de large au plus) et le son ; le son part vers
//!   la sortie audio du système (cpal) et sert d'horloge ; l'image suit cette horloge.
//! - Vitesses ×2, ×4, ×8 (J / L) : horloge système, son coupé, images en retard sautées.
//! - Lecture arrière : paquets d'images décodés à l'avance puis montrés à l'envers, sans son.
//! - Pause et pas à pas : l'image exacte est décodée en pleine résolution.
//!
//! Sans sortie audio disponible, l'horloge est celle du système.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use inspecto_core::tools::Tools;
use std::collections::VecDeque;
use std::io::Read;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Ce que le lecteur doit savoir du fichier.
#[derive(Clone)]
pub struct Media {
    pub path: PathBuf,
    pub fps: f64,
    pub frames: i64,
    pub width: u32,
    pub height: u32,
    pub audio_tracks: usize,
}

/// Instant de départ demandé à FFmpeg pour obtenir exactement l'image `frame` : FFmpeg écarte
/// les images dont l'horodatage précède -ss, on vise donc un quart d'image avant.
fn seek_seconds(frame: i64, fps: f64) -> String {
    format!("{:.6}", ((frame as f64 - 0.25) / fps).max(0.0))
}

fn even(x: u32) -> u32 {
    (x / 2 * 2).max(2)
}

/// Numéro d'image affichée, unique dans toute l'appli (jamais 0).
fn next_picture_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Image décodée pour le lecteur : l'image affichée et la luminance Y de la source (8 bits, plage
/// de la source), à la même taille.
pub struct Pic {
    pub img: ColorImage,
    pub luma: Vec<u8>,
}

/// Décode des images RVBA à partir de `frame`, à la taille (w, h), dans un canal borné.
/// Le processus s'arrête dès que le récepteur est abandonné.
fn spawn_video(tools: &Tools, m: &Media, frame: i64, w: u32, h: u32, count: Option<u32>) -> Receiver<Pic> {
    let (tx, rx) = mpsc::sync_channel::<Pic>(3);
    let mut cmd = inspecto_core::tools::command(&tools.ffmpeg);
    cmd.args(["-hide_banner", "-nostdin", "-v", "error", "-ss", &seek_seconds(frame, m.fps), "-i"])
        .arg(&m.path)
        // L'image RVBA, et dans le canal alpha la luminance Y de la source sur 8 bits (zébra des
        // niveaux), réduite de la même façon. Deux réductions séparées : l'image RVBA reste celle
        // d'une conversion directe.
        .args(["-an", "-sn", "-dn", "-filter_complex", &format!(
            "[0:v:0]split[a][b];[a]scale={w}:{h}:flags=bilinear,format=rgba[c];[b]scale={w}:{h}:flags=bilinear,format=yuv444p,extractplanes=y[y];[c][y]alphamerge[out]"
        ), "-map", "[out]"]);
    if let Some(n) = count {
        cmd.args(["-frames:v", &n.to_string()]);
    }
    cmd.args(tools.passthrough).args(["-f", "rawvideo", "pipe:1"]).stdout(Stdio::piped()).stderr(Stdio::null());
    std::thread::spawn(move || {
        let Ok(mut child) = cmd.spawn() else { return };
        let mut out = child.stdout.take().unwrap();
        let mut buf = vec![0u8; (w * h * 4) as usize];
        while out.read_exact(&mut buf).is_ok() {
            let luma: Vec<u8> = buf.chunks_exact_mut(4).map(|px| std::mem::replace(&mut px[3], 255)).collect();
            let img = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &buf);
            if tx.send(Pic { img, luma }).is_err() {
                break;
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    });
    rx
}

/// Sortie audio : FFmpeg décode la piste au format de la carte son, cpal la joue.
struct AudioOut {
    _stream: cpal::Stream,
    /// Images audio (échantillons par canal) réellement jouées.
    played: Arc<AtomicU64>,
    rate: u32,
    stop: Arc<AtomicBool>,
    /// Plus aucun son ne viendra : piste terminée ou illisible, ou sortie en erreur.
    ended: Arc<AtomicBool>,
}

impl Drop for AudioOut {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn start_audio(tools: &Tools, m: &Media, track: usize, frame: i64, muted: Arc<AtomicBool>) -> Option<AudioOut> {
    if m.audio_tracks == 0 {
        return None;
    }
    let device = cpal::default_host().default_output_device()?;
    let supported = device.default_output_config().ok()?;
    let format = supported.sample_format();
    let config = supported.config();
    let (ch, rate) = (config.channels as usize, config.sample_rate);
    let buf: Arc<Mutex<VecDeque<f32>>> = Arc::new(Mutex::new(VecDeque::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let ended = Arc::new(AtomicBool::new(false));
    let played = Arc::new(AtomicU64::new(0));

    let fill = {
        let (buf, played, muted) = (buf.clone(), played.clone(), muted.clone());
        move |out: &mut [f32]| {
            let mut b = buf.lock().unwrap();
            let mute = muted.load(Ordering::Relaxed);
            let mut got = 0usize;
            for s in out.iter_mut() {
                *s = match b.pop_front() {
                    Some(v) => {
                        got += 1;
                        if mute { 0.0 } else { v }
                    }
                    None => 0.0,
                };
            }
            played.fetch_add((got / ch) as u64, Ordering::Relaxed);
        }
    };
    // Sortie débranchée ou en erreur : l'horloge repasse sur celle du système (voir `update`).
    let err = {
        let ended = ended.clone();
        move |_e| ended.store(true, Ordering::Relaxed)
    };
    // La sortie est ouverte avant de lancer le décodage : si elle ne s'ouvre pas, rien n'est
    // lancé (ni fil, ni FFmpeg).
    let stream = match format {
        cpal::SampleFormat::F32 => device.build_output_stream::<f32, _, _>(config, move |d: &mut [f32], _| fill(d), err, None).ok()?,
        cpal::SampleFormat::I16 => {
            let mut tmp: Vec<f32> = Vec::new();
            device
                .build_output_stream::<i16, _, _>(
                    config,
                    move |d: &mut [i16], _| {
                        tmp.resize(d.len(), 0.0);
                        fill(&mut tmp);
                        for (o, v) in d.iter_mut().zip(&tmp) {
                            *o = (v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                        }
                    },
                    err,
                    None,
                )
                .ok()?
        }
        _ => return None,
    };
    stream.play().ok()?;

    // Décodage vers la mémoire tampon (2 s au plus d'avance).
    let mut cmd = inspecto_core::tools::command(&tools.ffmpeg);
    cmd.args(["-hide_banner", "-nostdin", "-v", "error", "-ss", &seek_seconds(frame, m.fps), "-i"])
        .arg(&m.path)
        .args(["-map", &format!("0:a:{track}"), "-vn", "-ac", &ch.to_string(), "-ar", &rate.to_string(), "-f", "f32le", "pipe:1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let cap = rate as usize * ch * 2;
    {
        let (buf, stop, ended) = (buf.clone(), stop.clone(), ended.clone());
        std::thread::spawn(move || {
            if let Ok(mut child) = cmd.spawn() {
                let mut out = child.stdout.take().unwrap();
                let mut raw = vec![0u8; 4 * ch * 1024];
                let mut rest: Vec<u8> = Vec::new();
                'read: while !stop.load(Ordering::Relaxed) {
                    let n = match out.read(&mut raw) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    rest.extend_from_slice(&raw[..n]);
                    let usable = rest.len() / 4 * 4;
                    let samples: Vec<f32> = rest[..usable].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
                    rest.drain(..usable);
                    loop {
                        if stop.load(Ordering::Relaxed) {
                            break 'read;
                        }
                        if buf.lock().unwrap().len() < cap {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    buf.lock().unwrap().extend(samples);
                }
                let _ = child.kill();
                let _ = child.wait();
            }
            // Plus de son à venir (fin de la piste, piste illisible).
            ended.store(true, Ordering::Relaxed);
        });
    }
    Some(AudioOut { _stream: stream, played, rate, stop, ended })
}

/// Nombre maximal d'images gardées en mémoire par paquet de lecture arrière.
const REVERSE_MAX_FRAMES: i64 = 16;

/// Lecture arrière : un fil décode des paquets d'images de plus en plus tôt dans le fichier et
/// les envoie de la dernière à la première. Aux vitesses ×2, ×4, ×8, seule une image sur 2, 4
/// ou 8 est gardée (celles qui seront montrées) : la mémoire reste bornée. Le son est coupé.
fn spawn_reverse(tools: &Tools, m: &Media, from: i64, w: u32, h: u32, step: i64) -> Receiver<(i64, Pic)> {
    let step = step.max(1);
    let (tx, rx) = mpsc::sync_channel::<(i64, Pic)>(4);
    let (tools, m) = (tools.clone(), m.clone());
    std::thread::spawn(move || {
        let chunk = ((m.fps * 0.5).round() as i64).clamp(4, REVERSE_MAX_FRAMES) * step;
        let mut end = from; // première image déjà montrée : on décode ce qui la précède
        while end > 0 {
            let start = (end - chunk).max(0);
            let rx = spawn_video(&tools, &m, start, w, h, Some((end - start) as u32));
            // On garde les images end-1, end-1-step, end-1-2*step…
            let kept: Vec<(i64, Pic)> = rx.iter().enumerate().map(|(i, img)| (start + i as i64, img)).filter(|(f, _)| (end - 1 - f) % step == 0).collect();
            if kept.is_empty() {
                return;
            }
            for item in kept.into_iter().rev() {
                if tx.send(item).is_err() {
                    return;
                }
            }
            end = start;
        }
    });
    rx
}

/// Durée minimale d'une boucle IN-OUT, en secondes.
const MIN_LOOP_S: f64 = 0.5;

/// Vitesses proposées par J et L (images par image de temps réel).
const SPEEDS: [i32; 4] = [1, 2, 4, 8];

/// Vitesse après un appui sur L (`forward`) ou J : même sens, cran suivant (jusqu'à ×8) ;
/// à l'arrêt ou dans l'autre sens, ×1 dans le sens demandé.
fn next_speed(current: i32, forward: bool) -> i32 {
    let dir = if forward { 1 } else { -1 };
    if current.signum() == dir {
        let k = SPEEDS.iter().position(|s| *s == current.abs()).unwrap_or(0);
        SPEEDS[(k + 1).min(SPEEDS.len() - 1)] * dir
    } else {
        dir
    }
}

enum Stream {
    Forward(Receiver<Pic>),
    Reverse(Receiver<(i64, Pic)>),
}

pub struct Player {
    tools: Tools,
    pub media: Media,
    /// Image affichée (0 = première image du fichier).
    pub frame: i64,
    /// Vitesse : 0 = pause, positive en avant, négative en arrière (±1, 2, 4, 8).
    pub speed: i32,
    /// Piste audio écoutée (0 = première).
    pub track: usize,
    /// Points d'entrée et de sortie, et lecture en boucle entre eux.
    pub mark_in: Option<i64>,
    pub mark_out: Option<i64>,
    pub looping: bool,
    muted: Arc<AtomicBool>,
    texture: Option<TextureHandle>,
    /// Luminance de l'image affichée (zébra des niveaux), sa taille, et le numéro de l'image
    /// affichée : unique dans toute l'appli (`next_picture_id`), il ne se répète pas d'un fichier
    /// à l'autre, ce qui permet de garder en cache ce qui est calculé sur l'image.
    luma: Option<(Vec<u8>, [usize; 2])>,
    pub shown: u64,
    preview: (u32, u32),
    stream: Option<Stream>,
    video_next: i64,
    audio: Option<AudioOut>,
    play_t0: Instant,
    play_from: i64,
    still_tx: Sender<i64>,
    still_rx: Receiver<(i64, Option<Pic>)>,
    still_wanted: Option<i64>,
    /// L'image demandée n'a pas pu être décodée (fin réelle du fichier, fichier retiré).
    pub no_picture: bool,
    /// Dernière avancée de l'horloge audio : (échantillons joués, instant).
    audio_progress: (u64, Instant),
}

impl Player {
    pub fn new(tools: Tools, media: Media, ctx: egui::Context) -> Player {
        let pw = even(media.width.min(1280));
        let ph = even((media.height as f64 * pw as f64 / media.width.max(1) as f64).round() as u32);
        // Arrêt sur image : un fil dédié décode la dernière image demandée, en pleine résolution.
        let (still_tx, req_rx) = mpsc::channel::<i64>();
        let (res_tx, still_rx) = mpsc::channel::<(i64, Option<Pic>)>();
        {
            let (tools, m) = (tools.clone(), media.clone());
            std::thread::spawn(move || {
                while let Ok(mut f) = req_rx.recv() {
                    while let Ok(next) = req_rx.try_recv() {
                        f = next;
                    }
                    let rx = spawn_video(&tools, &m, f, even(m.width), even(m.height), Some(1));
                    // Pas d'image : on le dit, pour ne pas laisser l'ancienne image à l'écran.
                    if res_tx.send((f, rx.recv().ok())).is_err() {
                        break;
                    }
                    // L'interface ne se redessine pas d'elle-même en pause : on la réveille.
                    ctx.request_repaint();
                }
            });
        }
        let mut p = Player {
            tools,
            media,
            frame: 0,
            speed: 0,
            track: 0,
            mark_in: None,
            mark_out: None,
            looping: false,
            muted: Arc::new(AtomicBool::new(false)),
            texture: None,
            luma: None,
            shown: 0,
            preview: (pw, ph),
            stream: None,
            video_next: 0,
            audio: None,
            play_t0: Instant::now(),
            play_from: 0,
            still_tx,
            still_rx,
            still_wanted: None,
            no_picture: false,
            audio_progress: (0, Instant::now()),
        };
        p.request_still();
        p
    }

    pub fn playing(&self) -> bool {
        self.speed != 0
    }

    fn request_still(&mut self) {
        self.still_wanted = Some(self.frame);
        let _ = self.still_tx.send(self.frame);
    }

    pub fn last_frame(&self) -> i64 {
        (self.media.frames - 1).max(0)
    }

    pub fn muted(&self) -> bool {
        self.muted.load(Ordering::Relaxed)
    }

    pub fn toggle_mute(&mut self) {
        self.muted.store(!self.muted(), Ordering::Relaxed);
    }

    /// Bornes de la boucle : IN (ou début) et OUT (ou fin).
    fn loop_range(&self) -> (i64, i64) {
        let a = self.mark_in.unwrap_or(0).clamp(0, self.last_frame());
        let b = self.mark_out.unwrap_or(self.last_frame()).clamp(a, self.last_frame());
        (a, b)
    }

    /// Lance la lecture à la vitesse `speed` depuis l'image courante.
    fn start(&mut self, speed: i32) {
        self.stream = None;
        self.audio = None;
        if speed > 0 && self.frame >= self.last_frame() {
            self.frame = if self.looping { self.loop_range().0 } else { 0 };
        }
        if speed < 0 && self.frame <= 0 {
            self.frame = if self.looping { self.loop_range().1 } else { self.last_frame() };
        }
        let (w, h) = self.preview;
        if speed > 0 {
            self.stream = Some(Stream::Forward(spawn_video(&self.tools, &self.media, self.frame, w, h, None)));
            self.video_next = self.frame;
            // Le son ne suit qu'à vitesse normale.
            if speed == 1 {
                self.audio = start_audio(&self.tools, &self.media, self.track, self.frame, self.muted.clone());
            }
        } else {
            self.stream = Some(Stream::Reverse(spawn_reverse(&self.tools, &self.media, self.frame, w, h, -speed as i64)));
        }
        self.play_t0 = Instant::now();
        self.audio_progress = (0, Instant::now());
        self.play_from = self.frame;
        self.speed = speed;
        self.still_wanted = None;
    }

    pub fn play(&mut self) {
        self.start(1);
    }

    pub fn pause(&mut self) {
        self.speed = 0;
        self.stream = None;
        self.audio = None;
        self.request_still();
    }

    pub fn toggle(&mut self) {
        if self.playing() {
            self.pause()
        } else {
            self.play()
        }
    }

    /// L : lecture avant, puis ×2, ×4, ×8 à chaque appui. J : la même chose en arrière.
    pub fn shuttle(&mut self, forward: bool) {
        let next = next_speed(self.speed, forward);
        if next != self.speed {
            self.start(next);
        }
    }

    /// Déplacement à la souris sur la timeline : la lecture s'arrête et l'image suit le pointeur.
    pub fn scrub(&mut self, frame: i64) {
        let frame = frame.clamp(0, self.last_frame());
        if self.playing() {
            self.speed = 0;
            self.stream = None;
            self.audio = None;
        } else if frame == self.frame {
            return;
        }
        self.seek(frame);
    }

    pub fn seek(&mut self, frame: i64) {
        self.frame = frame.clamp(0, self.last_frame());
        if self.playing() {
            self.start(self.speed);
        } else {
            self.request_still();
        }
    }

    pub fn step(&mut self, delta: i64) {
        if self.playing() {
            self.speed = 0;
            self.stream = None;
            self.audio = None;
        }
        self.seek(self.frame + delta);
    }

    pub fn set_in(&mut self) {
        self.mark_in = Some(self.frame);
        if self.mark_out.is_some_and(|o| o < self.frame) {
            self.mark_out = None;
        }
    }

    pub fn set_out(&mut self) {
        self.mark_out = Some(self.frame);
        if self.mark_in.is_some_and(|i| i > self.frame) {
            self.mark_in = None;
        }
    }

    pub fn set_track(&mut self, track: usize) {
        if track != self.track && track < self.media.audio_tracks {
            self.track = track;
            if self.playing() {
                let f = self.frame;
                self.seek(f);
            }
        }
    }

    /// L'horloge audio n'avance que si du son est joué. Quand il n'en viendra plus (piste plus
    /// courte que l'image, piste illisible, sortie débranchée) et qu'elle s'est arrêtée, la
    /// lecture continue sur l'horloge du système à partir de l'image atteinte.
    fn leave_dead_audio_clock(&mut self) {
        let Some(a) = &self.audio else { return };
        let played = a.played.load(Ordering::Relaxed);
        if played != self.audio_progress.0 {
            self.audio_progress = (played, Instant::now());
        } else if a.ended.load(Ordering::Relaxed) && self.audio_progress.1.elapsed().as_millis() > 250 {
            self.play_from = self.clock();
            self.play_t0 = Instant::now();
            self.audio = None;
        }
    }

    /// Position de lecture courante, en images, d'après l'horloge audio ou système.
    fn clock(&self) -> i64 {
        let secs = match &self.audio {
            Some(a) => a.played.load(Ordering::Relaxed) as f64 / a.rate as f64,
            None => self.play_t0.elapsed().as_secs_f64(),
        };
        self.play_from + (secs * self.media.fps * self.speed as f64).floor() as i64
    }

    fn show(&mut self, ctx: &egui::Context, Pic { img, luma }: Pic) {
        self.luma = Some((luma, img.size));
        self.shown = next_picture_id();
        match &mut self.texture {
            Some(t) => t.set(img, TextureOptions::LINEAR),
            None => self.texture = Some(ctx.load_texture("player", img, TextureOptions::LINEAR)),
        }
    }

    /// À appeler à chaque rafraîchissement : avance la lecture et met l'image à jour.
    pub fn update(&mut self, ctx: &egui::Context) {
        while let Ok((f, img)) = self.still_rx.try_recv() {
            if !self.playing() && self.still_wanted == Some(f) {
                self.no_picture = img.is_none();
                if let Some(img) = img {
                    self.show(ctx, img);
                }
            }
        }
        if !self.playing() {
            return;
        }
        self.leave_dead_audio_clock();
        let clock = self.clock();
        let mut latest = None;
        match &self.stream {
            Some(Stream::Forward(rx)) => {
                // Les images en retard sur l'horloge sont sautées (vitesses rapides).
                while self.video_next <= clock {
                    match rx.try_recv() {
                        Ok(img) => {
                            latest = Some((self.video_next, img));
                            self.video_next += 1;
                        }
                        Err(_) => break,
                    }
                }
            }
            Some(Stream::Reverse(rx)) => {
                while let Ok((f, img)) = rx.try_recv() {
                    let done = f <= clock;
                    latest = Some((f, img));
                    if done {
                        break;
                    }
                }
            }
            None => {}
        }
        if let Some((f, img)) = latest {
            self.frame = f;
            self.no_picture = false;
            self.show(ctx, img);
        }
        let (a, b) = self.loop_range();
        // Une boucle de moins d'une demi-seconde relancerait FFmpeg sans arrêt : elle n'est pas
        // jouée en boucle, la lecture s'arrête à sa borne.
        let looping = self.looping && (b - a) as f64 >= self.media.fps * MIN_LOOP_S;
        if self.speed > 0 && clock >= if self.looping { b } else { self.last_frame() } {
            if looping {
                self.frame = a;
                self.start(self.speed);
            } else {
                self.frame = if self.looping { b } else { self.last_frame() };
                self.pause();
            }
        } else if self.speed < 0 && clock <= if self.looping { a } else { 0 } {
            if looping {
                self.frame = b;
                self.start(self.speed);
            } else {
                self.frame = if self.looping { a } else { 0 };
                self.pause();
            }
        }
        ctx.request_repaint();
    }

    pub fn texture(&self) -> Option<&TextureHandle> {
        self.texture.as_ref()
    }

    pub fn luma(&self) -> Option<(&[u8], [usize; 2])> {
        self.luma.as_ref().map(|(l, s)| (l.as_slice(), *s))
    }

    pub fn aspect(&self) -> f32 {
        self.media.width.max(1) as f32 / self.media.height.max(1) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::{next_picture_id, next_speed};

    #[test]
    fn numeros_d_image_uniques() {
        // Le cache du zébra repose sur ce numéro : deux images, même de deux lecteurs, diffèrent.
        let a: Vec<u64> = (0..1000).map(|_| next_picture_id()).collect();
        let b: std::collections::HashSet<_> = a.iter().collect();
        assert_eq!(b.len(), a.len());
        assert!(!a.contains(&0));
    }

    #[test]
    fn j_k_l() {
        // L, L, L, L, L : 1, 2, 4, 8, 8.
        let mut v = 0;
        let mut seen = Vec::new();
        for _ in 0..5 {
            v = next_speed(v, true);
            seen.push(v);
        }
        assert_eq!(seen, [1, 2, 4, 8, 8]);
        // J pendant la lecture avant : lecture arrière ×1, puis ×2.
        assert_eq!(next_speed(4, false), -1);
        assert_eq!(next_speed(-1, false), -2);
        // L pendant la lecture arrière : avant ×1.
        assert_eq!(next_speed(-8, true), 1);
    }
}
