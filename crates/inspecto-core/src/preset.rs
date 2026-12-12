//! Presets : un profil de contrôles nommé (contrôles cochés, réglages, norme de loudness, spec
//! de livraison), enregistré dans l'appli ou échangé en fichier JSON.
//!
//! Un fichier venant d'ailleurs est nettoyé à la lecture : contrôles inconnus retirés, réglages
//! inconnus ou hors bornes ignorés ou ramenés dans leurs bornes, norme inconnue oubliée.

use crate::profile::{Profile, CATALOG};
use serde::{Deserialize, Serialize};

/// Version du format de fichier. Un fichier d'une version plus récente est refusé.
pub const FORMAT: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    /// Version du format (absente des presets enregistrés par la 0.3).
    #[serde(default = "format")]
    pub inspecto_preset: u32,
    pub name: String,
    pub profile: Profile,
}

fn format() -> u32 {
    FORMAT
}

impl Preset {
    pub fn new(name: impl Into<String>, profile: Profile) -> Preset {
        Preset { inspecto_preset: FORMAT, name: name.into(), profile }
    }

    pub fn from_json(txt: &str) -> anyhow::Result<Preset> {
        let p: Preset = serde_json::from_str(txt)?;
        anyhow::ensure!(p.inspecto_preset <= FORMAT, "preset made by a newer inspecto (format {})", p.inspecto_preset);
        anyhow::ensure!(!p.name.trim().is_empty(), "preset without a name");
        Ok(p.sanitized())
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// Le même preset, réglages repassés par les bornes de `PARAMS`.
    pub fn sanitized(self) -> Preset {
        let src = self.profile;
        let mut p = Profile::new(src.kind);
        p.enabled = src.enabled.into_iter().filter(|id| CATALOG.iter().any(|d| d.id == id)).collect();
        for (k, v) in &src.values {
            p.set_value(k, *v);
        }
        p.standard = src.standard.filter(|s| crate::loudness::standard(s).is_some());
        p.spec = src.spec;
        Preset { inspecto_preset: FORMAT, name: self.name.trim().to_string(), profile: p }
    }
}

/// Presets fournis avec inspecto, proposés dans la liste sans import. Le fichier JSON de
/// `presets/` est leur seule source (embarqué à la compilation).
const BUILTIN: &[&str] = &[include_str!("../../../presets/PAD_France_CST-RT-040.json")];

/// Presets fournis avec inspecto, dans l'ordre de la liste.
pub fn builtin() -> Vec<Preset> {
    BUILTIN.iter().filter_map(|t| Preset::from_json(t).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::ProfileKind;

    /// Preset PAD France fourni avec inspecto.
    const PAD_FRANCE: &str = BUILTIN[0];

    #[test]
    fn presets_fournis_lisibles() {
        // Un preset fourni illisible disparaîtrait de la liste sans message : il doit se lire.
        assert_eq!(builtin().len(), BUILTIN.len());
        assert_eq!(builtin()[0].name, "PAD France (CST-RT-040)");
        // Master : avertissements des logiciels de montage cochés, comme le profil Master.
        assert!(builtin()[0].profile.on("edit_warning"));
    }

    #[test]
    fn preset_pad_france_livre() {
        let p = Preset::from_json(PAD_FRANCE).unwrap().profile;
        assert!(p.on("spec") && p.on("gamut") && p.on("temporal") && p.on("true_peak") && !p.on("legal"));
        assert_eq!(p.v("true_peak.max"), -3.0);
        assert_eq!(p.standard().map(|s| s.id), Some("cst_rt040"));
        let long = p.loudness_rules(3000.0);
        assert!(!long.ceiling && long.tolerance == 1.0 && long.lra_max == Some(20.0) && long.short_term_max.is_none());
        let short = p.loudness_rules(30.0);
        assert!(short.ceiling && short.short_term_max == Some(-20.0) && short.lra_max.is_none());
        let s = p.spec.unwrap();
        assert_eq!((s.width, s.height, s.audio_tracks, s.containers.clone()), (Some(1920), Some(1080), Some(8), vec!["mxf".to_string()]));
    }

    #[test]
    fn aller_retour_et_nettoyage() {
        let mut p = Profile::new(ProfileKind::Master);
        p.apply_standard("ebu_r128");
        let pr = Preset::new("Mine", p);
        assert_eq!(Preset::from_json(&pr.to_json()).unwrap(), pr);
        // Fichier abîmé ou trafiqué : valeurs bornées, inconnus retirés.
        let bad = r#"{"name":" x ","profile":{"kind":"Rushes","enabled":["decode","nope"],"values":{"legal.ratio":1e9,"zzz":1},"standard":"no_such"}}"#;
        let q = Preset::from_json(bad).unwrap();
        assert_eq!(q.name, "x");
        assert!(q.profile.on("decode") && !q.profile.enabled.contains("nope"));
        assert_eq!(q.profile.v("legal.ratio"), 100.0);
        assert!(q.profile.standard.is_none() && !q.profile.values.contains_key("zzz"));
        assert!(Preset::from_json(r#"{"inspecto_preset":99,"name":"x","profile":{"kind":"Master","enabled":[]}}"#).is_err());
    }
}

