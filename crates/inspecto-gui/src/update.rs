//! Détection de mise à jour, comme dans les autres applis de Noar : au lancement, lecture du
//! `version.json` du dépôt GitHub ; si sa version est plus récente, une fenêtre le propose
//! (Télécharger / Annuler). Une version refusée n'est plus proposée.
//!
//! Le fichier est lu avec le `curl` du système (macOS, et Windows 10 ou plus récent) : pas de
//! client HTTP ajouté à l'appli. Toute erreur (hors ligne, pas de curl) est ignorée sans bruit.

use std::sync::{Arc, Mutex};

pub const VERSION_URL: &str = "https://raw.githubusercontent.com/noar-justedit/inspecto/main/version.json";
const REPO_URL: &str = "https://github.com/noar-justedit/inspecto/";
pub const RELEASES_URL: &str = "https://github.com/noar-justedit/inspecto/releases/latest";

/// Version proposée et adresse de téléchargement.
#[derive(Clone, Debug, PartialEq)]
pub struct Available {
    pub version: String,
    pub url: String,
}

/// `a` est-elle strictement plus récente que `b` (X.Y.Z) ?
pub fn newer(a: &str, b: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> { s.trim().trim_start_matches('v').split('.').map(|n| n.parse().unwrap_or(0)).collect() };
    let (pa, pb) = (parse(a), parse(b));
    for i in 0..pa.len().max(pb.len()) {
        let (x, y) = (pa.get(i).copied().unwrap_or(0), pb.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

/// Lit le contenu de `version.json` : version plus récente que `current`, sinon rien.
pub fn parse(body: &str, current: &str) -> Option<Available> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let version = v.get("version")?.as_str()?.trim().trim_start_matches('v').to_string();
    // Le fichier vient du réseau : le numéro affiché n'est fait que de chiffres et de points.
    let plain = !version.is_empty() && version.len() <= 20 && version.split('.').all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    if !plain || !newer(&version, current) {
        return None;
    }
    // Seule une adresse du dépôt d'inspecto est ouverte.
    let url = ["download", "url"]
        .iter()
        .find_map(|k| v.get(*k).and_then(|u| u.as_str()))
        .filter(|u| u.starts_with(REPO_URL))
        .unwrap_or(RELEASES_URL)
        .to_string();
    Some(Available { version, url })
}

fn curl() -> std::path::PathBuf {
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        std::path::Path::new(&root).join("System32").join("curl.exe")
    }
    #[cfg(not(windows))]
    {
        std::path::PathBuf::from("/usr/bin/curl")
    }
}

/// Lance la vérification en arrière-plan ; le résultat arrive dans `out`.
pub fn check(current: &'static str, out: Arc<Mutex<Option<Available>>>, ctx: eframe::egui::Context) {
    std::thread::spawn(move || {
        let Ok(o) = inspecto_core::tools::command(curl()).args(["-q", "-fsSL", "--proto", "=https", "--proto-redir", "=https", "--max-time", "6", "--max-filesize", "65536", VERSION_URL]).output() else { return };
        if !o.status.success() {
            return;
        }
        if let Some(a) = parse(&String::from_utf8_lossy(&o.stdout), current) {
            *out.lock().unwrap() = Some(a);
            ctx.request_repaint();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparaison_de_versions() {
        assert!(newer("0.3.2", "0.3.1"));
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("1.0", "0.9.9"));
        assert!(!newer("0.3.1", "0.3.1"));
        assert!(!newer("0.3.0", "0.3.1"));
    }

    #[test]
    fn lecture_du_fichier() {
        let j = r#"{"name":"inspecto","version":"0.4.0","download":"https://github.com/noar-justedit/inspecto/releases/latest"}"#;
        assert_eq!(parse(j, "0.3.1").unwrap().version, "0.4.0");
        assert!(parse(j, "0.4.0").is_none());
        // Une adresse hors GitHub n'est jamais ouverte.
        let bad = r#"{"version":"9.0.0","download":"https://example.com/x.exe"}"#;
        assert_eq!(parse(bad, "0.3.1").unwrap().url, RELEASES_URL);
        assert!(parse("not json", "0.3.1").is_none());
        // Ni un autre dépôt, ni un faux domaine.
        for u in ["https://github.com/someone/else/releases", "https://github.com.evil.com/noar-justedit/inspecto/", "http://github.com/noar-justedit/inspecto/x"] {
            let j = format!(r#"{{"version":"9.0.0","download":"{u}"}}"#);
            assert_eq!(parse(&j, "0.3.1").unwrap().url, RELEASES_URL, "{u}");
        }
        // Un numéro qui n'en est pas un n'est pas proposé.
        assert!(parse(r#"{"version":"9.9.9 click here"}"#, "0.3.1").is_none());
        assert!(parse(r#"{"version":"v0.5.0"}"#, "0.3.1").is_some());
    }
}
