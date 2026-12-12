//! Localisation des exécutables FFmpeg et ffprobe.
//!
//! Ordre de recherche : variable INSPECTO_FFMPEG_DIR, dossier de l'exécutable inspecto
//! (FFmpeg embarqué dans l'appli), puis le PATH.

use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
    /// Option qui garde chaque image décodée telle quelle (ni doublée ni supprimée) :
    /// `-fps_mode` depuis FFmpeg 5.1, `-vsync` avant.
    pub passthrough: [&'static str; 2],
}

impl Tools {
    pub fn locate() -> anyhow::Result<Tools> {
        let exe = |name: &str| {
            if cfg!(windows) {
                format!("{name}.exe")
            } else {
                name.to_string()
            }
        };
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Ok(d) = std::env::var("INSPECTO_FFMPEG_DIR") {
            dirs.push(PathBuf::from(d));
        }
        if let Ok(me) = std::env::current_exe() {
            if let Some(d) = me.parent() {
                dirs.push(d.to_path_buf());
            }
        }
        if let Some(path) = std::env::var_os("PATH") {
            dirs.extend(std::env::split_paths(&path));
        }
        let find = |name: &str| {
            dirs.iter()
                .map(|d| d.join(exe(name)))
                .find(|p| p.is_file())
                .ok_or_else(|| anyhow::anyhow!("{name} introuvable"))
        };
        let ffmpeg = find("ffmpeg")?;
        let ffprobe = find("ffprobe")?;
        let passthrough = if has_fps_mode(&ffmpeg) { ["-fps_mode", "passthrough"] } else { ["-vsync", "passthrough"] };
        Ok(Tools { ffmpeg, ffprobe, passthrough })
    }
}

/// Vrai si FFmpeg connaît l'option `-fps_mode` (version 5.1 ou plus récente).
fn has_fps_mode(ffmpeg: &std::path::Path) -> bool {
    let out = command(ffmpeg).args(["-hide_banner", "-h", "full"]).output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).contains("-fps_mode")).unwrap_or(true)
}

/// Commande pour lancer FFmpeg, ffprobe ou un utilitaire système. Sous Windows, le processus
/// n'ouvre pas de fenêtre de console (sans ça, chaque passe fait clignoter un terminal).
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    #[allow(unused_mut)]
    let mut c = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

/// Options de lecture placées avant `-i`. `-ignore_chapters` n'existe que dans le lecteur
/// MOV/MP4 (FFmpeg refuse de démarrer si on la passe pour un autre conteneur).
/// `-noautorotate` : l'analyse lit l'image telle qu'elle est codée, sans appliquer la rotation
/// d'affichage, pour que largeur et hauteur soient celles annoncées par ffprobe.
pub fn input_opts(container: &str, window: Option<&Window>) -> Vec<String> {
    let mut v: Vec<String> = ["-hide_banner", "-nostdin", "-v", "error", "-noautorotate"].map(String::from).to_vec();
    if container.contains("mov") || container.contains("mp4") {
        v.extend(["-ignore_chapters", "1"].map(String::from));
    }
    if let Some(w) = window {
        v.extend(w.args());
    }
    v
}

/// Portion d'un fichier à lire : de l'image `start` à l'image `end` comprises (relatives au début
/// du fichier), à la cadence `rate`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub start: i64,
    pub end: i64,
    pub rate: f64,
}

impl Window {
    pub fn frames(&self) -> i64 {
        self.end - self.start + 1
    }

    pub fn seconds(&self) -> f64 {
        self.frames() as f64 / self.rate
    }

    /// Début de la lecture, en secondes : un quart d'image avant l'image `start`, pour que
    /// l'arrondi des horodatages ne la fasse pas sauter (même règle que le lecteur).
    pub fn start_s(&self) -> f64 {
        (self.start as f64 - 0.25).max(0.0) / self.rate
    }

    /// Options de lecture (avant `-i`) : `-ss` et `-t`. FFmpeg décode depuis l'image clé
    /// précédente et ne rend qu'à partir de `-ss` : la première image rendue est bien `start`.
    pub fn args(&self) -> [String; 4] {
        ["-ss".into(), format!("{:.6}", self.start_s()), "-t".into(), format!("{:.6}", (self.end as f64 + 0.75) / self.rate - self.start_s())]
    }
}

/// Chemin absolu d'un fichier. Certaines passes changent de dossier de travail : un chemin
/// relatif n'y désignerait plus le même fichier.
pub fn absolute(p: &std::path::Path) -> std::path::PathBuf {
    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Lit les lignes de `stderr` d'un processus dans un fil (sans ça, son tuyau peut se remplir
/// et bloquer le processus). Garde au plus `max` lignes non vides.
pub fn collect_stderr(stderr: std::process::ChildStderr, max: usize) -> std::thread::JoinHandle<Vec<String>> {
    std::thread::spawn(move || {
        let mut v = Vec::new();
        for l in lines(stderr) {
            if !l.trim().is_empty() && v.len() < max {
                v.push(l);
            }
        }
        v
    })
}

/// Lignes d'une sortie de processus, jusqu'à sa fin. Un octet invalide en UTF-8 (nom de fichier
/// ou métadonnée dans un autre encodage) est remplacé au lieu d'arrêter la lecture : une sortie
/// qui n'est plus lue remplit le tuyau et bloque le processus.
pub fn lines(r: impl std::io::Read) -> impl Iterator<Item = String> {
    use std::io::BufRead;
    std::io::BufReader::new(r).split(b'\n').map_while(Result::ok).map(|mut b| {
        if b.last() == Some(&b'\r') {
            b.pop();
        }
        String::from_utf8_lossy(&b).into_owned()
    })
}

/// Attend la fin d'un processus en surveillant l'arrêt demandé par l'utilisateur : le
/// processus est tué si l'analyse est arrêtée. Renvoie `None` dans ce cas.
pub fn wait_or_kill(child: &mut std::process::Child, ctl: &crate::control::Control) -> std::io::Result<Option<std::process::ExitStatus>> {
    wait_or_kill_within(child, ctl, None)
}

/// Comme `wait_or_kill`, et le processus est aussi tué s'il dure plus que `limit`. Tué aussi si
/// son état ne peut pas être lu : il ne reste jamais en arrière-plan.
pub fn wait_or_kill_within(child: &mut std::process::Child, ctl: &crate::control::Control, limit: Option<std::time::Duration>) -> std::io::Result<Option<std::process::ExitStatus>> {
    let deadline = limit.map(|l| std::time::Instant::now() + l);
    let kill = |child: &mut std::process::Child| {
        let _ = child.kill();
        let _ = child.wait();
    };
    loop {
        if ctl.cancelled() || deadline.is_some_and(|d| std::time::Instant::now() > d) {
            kill(child);
            return Ok(None);
        }
        match child.try_wait() {
            Ok(Some(st)) => return Ok(Some(st)),
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(20)),
            Err(e) => {
                kill(child);
                return Err(e);
            }
        }
    }
}

/// Dossier temporaire propre à une passe, supprimé quand la valeur sort de portée (y compris
/// sur une erreur). Le nom n'est pas devinable et le dossier ne doit pas déjà exister.
pub struct TempDir(pub std::path::PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> std::io::Result<TempDir> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        for _ in 0..8 {
            let name = format!("inspecto-{tag}-{}-{:x}-{}", std::process::id(), nanos, N.fetch_add(1, Ordering::Relaxed));
            let dir = std::env::temp_dir().join(name);
            match std::fs::create_dir(&dir) {
                Ok(()) => return Ok(TempDir(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(std::io::Error::other("temporary folder"))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn lignes_lues_jusqu_au_bout() {
        // Un octet invalide en UTF-8 (Latin-1 « é ») n'arrête pas la lecture ; fins de ligne Windows.
        let out = b"frame=1\r\nerreur caf\xe9\nframe=3\n";
        let v: Vec<String> = super::lines(&out[..]).collect();
        assert_eq!(v, ["frame=1", "erreur caf\u{fffd}", "frame=3"]);
    }
}
