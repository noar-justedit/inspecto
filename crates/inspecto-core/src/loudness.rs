//! Normes de loudness : valeurs des normes courantes, règles appliquées à une mesure.
//!
//! **Seul endroit où les valeurs d'une norme sont écrites.** Choisir une norme remplit les
//! réglages du contrôle Loudness et le seuil du contrôle True peak (`Profile::apply_standard`).

use crate::event::Severity;

/// Règles propres aux programmes courts d'une norme (ex. CST-RT-040 : 2 minutes ou moins).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShortForm {
    pub max_s: f64,
    /// Short-term maximal (LUFS).
    pub short_term_max: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Standard {
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub target: f64,
    /// Tolérance de la norme (LU). `None` : la norme n'en donne pas, inspecto applique ±1 LU.
    pub tolerance: Option<f64>,
    pub true_peak: f64,
    /// Short-term maximal (LUFS), 0 = pas de limite.
    pub short_term_max: f64,
    /// LRA maximal et minimal (LU), 0 = pas de limite.
    pub lra_max: f64,
    pub lra_min: f64,
    /// Programmes courts : la cible devient un plafond et le short-term est limité.
    pub short_form: Option<ShortForm>,
    /// La norme se mesure sur les dialogues : inspecto mesure le programme entier.
    pub dialogue_gated: bool,
    /// Document de référence et date de vérification.
    pub source: &'static str,
}

/// Tolérance appliquée quand la norme n'en donne pas.
pub const DEFAULT_TOLERANCE: f64 = 1.0;

const fn st(id: &'static str, label: &'static str, group: &'static str, target: f64, tolerance: Option<f64>, true_peak: f64, source: &'static str) -> Standard {
    Standard { id, label, group, target, tolerance, true_peak, short_term_max: 0.0, lra_max: 0.0, lra_min: 0.0, short_form: None, dialogue_gated: false, source }
}

const fn gated(s: Standard) -> Standard {
    Standard { dialogue_gated: true, ..s }
}

const RTW: &str = "RTW, Worldwide Loudness Delivery Standards (Oct. 2024), checked Dec. 2026";

pub const STANDARDS: &[Standard] = &[
    Standard {
        lra_max: 20.0,
        lra_min: 5.0,
        short_form: Some(ShortForm { max_s: 120.0, short_term_max: -20.0 }),
        ..st("cst_rt040", "France PAD (CST-RT-040)", "Broadcast", -23.0, Some(1.0), -3.0, "CST-RT-040-TV v1.2 (13 Dec. 2016)")
    },
    st("ebu_r128", "EBU R128", "Broadcast", -23.0, Some(0.5), -1.0, "EBU R 128 v5 (Nov. 2023)"),
    Standard { short_term_max: -18.0, ..st("ebu_r128_s1", "EBU R128 s1 (short form)", "Broadcast", -23.0, Some(0.5), -1.0, "EBU R 128 s1, R 128 v5 (Nov. 2023)") },
    st("uk_dpp", "UK DPP", "Broadcast", -23.0, Some(1.0), -1.0, RTW),
    st("atsc_a85", "ATSC A/85 (USA, Canada)", "Broadcast", -24.0, Some(2.0), -2.0, RTW),
    st("op59", "OP-59 (Australia, NZ)", "Broadcast", -24.0, Some(1.0), -2.0, RTW),
    st("arib_trb32", "ARIB TR-B32 (Japan)", "Broadcast", -24.0, Some(1.0), -1.0, RTW),
    st("gyt_282", "GY/T 282 (China)", "Broadcast", -24.0, Some(2.0), -2.0, RTW),
    gated(st("netflix", "Netflix, Disney+, HBO", "Video platforms", -27.0, Some(2.0), -2.0, "Netflix Sound Mix Specifications v1.5, checked Dec. 2026")),
    gated(st("prime_video", "Amazon Prime Video", "Video platforms", -24.0, Some(2.0), -2.0, RTW)),
    st("spotify", "Spotify", "Music and podcast", -14.0, None, -1.0, "Spotify for Artists, checked Dec. 2026"),
    st("youtube", "YouTube", "Music and podcast", -14.0, None, -1.0, RTW),
    st("tidal", "TIDAL", "Music and podcast", -14.0, None, -1.0, RTW),
    st("apple", "Apple Music, Apple Podcasts", "Music and podcast", -16.0, Some(1.0), -1.0, RTW),
    st("amazon_music", "Amazon Music", "Music and podcast", -14.0, None, -2.0, RTW),
    st("deezer", "Deezer", "Music and podcast", -15.0, None, -1.0, RTW),
    st("aes_streaming", "AES Streaming (-20 to -16)", "Music and podcast", -18.0, Some(2.0), -1.0, RTW),
    st("sony_home", "Sony ASWG Home", "Music and podcast", -24.0, Some(2.0), -1.0, RTW),
    st("sony_portable", "Sony ASWG Portable", "Music and podcast", -18.0, Some(2.0), -1.0, RTW),
];

pub fn standard(id: &str) -> Option<&'static Standard> {
    STANDARDS.iter().find(|s| s.id == id)
}

/// Réglages qu'une norme remplit : (identifiant du réglage, valeur).
pub fn values(s: &Standard) -> [(&'static str, f64); 6] {
    [
        ("loudness.target", s.target),
        ("loudness.tolerance", s.tolerance.unwrap_or(DEFAULT_TOLERANCE)),
        ("loudness.short_term_max", s.short_term_max),
        ("loudness.lra_max", s.lra_max),
        ("loudness.lra_min", s.lra_min),
        ("true_peak.max", s.true_peak),
    ]
}

/// Règles appliquées à une mesure : réglages du profil, ajustés par la norme choisie.
#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    pub target: f64,
    pub tolerance: f64,
    /// La cible est un plafond : au-dessus, erreur ; en dessous, avertissement.
    pub ceiling: bool,
    pub short_term_max: Option<f64>,
    pub lra_max: Option<f64>,
    pub lra_min: Option<f64>,
    pub standard: Option<&'static Standard>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Measure {
    pub integrated: f64,
    pub lra: f64,
    pub short_term_max: f64,
}

/// Écarts d'une mesure par rapport aux règles : (sévérité, message).
pub fn judge(m: &Measure, r: &Rules) -> Vec<(Severity, String)> {
    let mut out = Vec::new();
    let d = m.integrated - r.target;
    if r.ceiling {
        if d > 0.05 {
            out.push((Severity::Error, format!("integrated {:.1} LUFS above the {:.1} LUFS maximum", m.integrated, r.target)));
        } else if d < -0.05 {
            out.push((Severity::Warning, format!("integrated {:.1} LUFS below {:.1} LUFS (allowed on justified request only)", m.integrated, r.target)));
        }
    } else if d.abs() > r.tolerance + 0.05 {
        out.push((Severity::Error, format!("integrated {:.1} LUFS, target {:.1} ±{:.1}", m.integrated, r.target, r.tolerance)));
    }
    if let Some(mx) = r.short_term_max {
        if m.short_term_max > mx + 0.05 {
            out.push((Severity::Error, format!("short-term up to {:.1} LUFS (max {:.1})", m.short_term_max, mx)));
        }
    }
    if let Some(mx) = r.lra_max {
        if m.lra > mx + 0.05 {
            out.push((Severity::Error, format!("LRA {:.1} LU (max {:.0})", m.lra, mx)));
        }
    }
    if let Some(mn) = r.lra_min {
        if m.lra < mn - 0.05 {
            out.push((Severity::Warning, format!("LRA {:.1} LU (advised minimum {:.0})", m.lra, mn)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(target: f64, tolerance: f64) -> Rules {
        Rules { target, tolerance, ceiling: false, short_term_max: None, lra_max: None, lra_min: None, standard: None }
    }

    #[test]
    fn tolerance_respectee() {
        let r = rules(-23.0, 1.0);
        assert!(judge(&Measure { integrated: -22.0, ..Default::default() }, &r).is_empty());
        assert!(judge(&Measure { integrated: -24.0, ..Default::default() }, &r).is_empty());
        assert_eq!(judge(&Measure { integrated: -21.8, ..Default::default() }, &r)[0].0, Severity::Error);
    }

    #[test]
    fn plafond() {
        let r = Rules { ceiling: true, short_term_max: Some(-20.0), ..rules(-23.0, 1.0) };
        assert_eq!(judge(&Measure { integrated: -22.5, short_term_max: -25.0, lra: 0.0 }, &r)[0].0, Severity::Error);
        assert_eq!(judge(&Measure { integrated: -25.0, short_term_max: -25.0, lra: 0.0 }, &r)[0].0, Severity::Warning);
        assert!(judge(&Measure { integrated: -23.0, short_term_max: -21.0, lra: 0.0 }, &r).is_empty());
        assert_eq!(judge(&Measure { integrated: -23.0, short_term_max: -19.0, lra: 0.0 }, &r).len(), 1);
    }

    #[test]
    fn identifiants_uniques_et_valeurs_plausibles() {
        let ids: std::collections::BTreeSet<_> = STANDARDS.iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), STANDARDS.len());
        for s in STANDARDS {
            assert!((-30.0..=-10.0).contains(&s.target) && (-5.0..=0.0).contains(&s.true_peak), "{}", s.id);
        }
    }
}
