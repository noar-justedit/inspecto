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
