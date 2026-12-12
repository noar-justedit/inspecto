//! Événement signalé par un détecteur : ce que l'utilisateur voit dans le rapport.

use crate::timecode::TcBase;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    /// Identifiant du contrôle qui a produit l'événement (ex. "temporal.hold").
    pub check: String,
    pub severity: Severity,
    /// Images relatives au début du fichier (0 = première image). -1 : sans position (fichier entier).
    pub start_frame: i64,
    pub end_frame: i64,
    pub tc_in: String,
    pub tc_out: String,
    pub label: String,
    pub detail: String,
    /// Détecteur non encore validé sur de vrais rushes.
    #[serde(default)]
    pub experimental: bool,
    /// Piste audio concernée (1 = première), pour les contrôles audio.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub track: Option<u32>,
    /// Canal de la piste (1 = premier), pour un défaut relevé sur un seul canal.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub channel: Option<u32>,
    /// Vignette JPEG (base64), ajoutée au moment du rapport.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub thumbnail: Option<String>,
    /// Numéro de l'événement dans son fichier (1, 2, 3…), dans l'ordre du rapport.
    #[serde(default)]
    pub id: u32,
    /// Ignoré par l'utilisateur (faux positif) : hors verdict, listé à part dans le rapport.
    #[serde(default)]
    pub ignored: bool,
    /// Événement regroupé : positions (début, fin) de chaque occurrence. Vide sinon.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub occurrences: Vec<(i64, i64)>,
    /// Zone de l'image en cause, en pixels du flux vidéo : épaisseurs haut, bas, gauche, droite
    /// (bords noirs). Le lecteur la fait clignoter.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub area: Option<[u32; 4]>,
}

/// Contexte timecode d'un fichier : convertit les numéros d'image en TC source.
#[derive(Clone, Copy, Debug)]
pub struct TcCtx {
    pub base: TcBase,
    /// Numéro d'image du TC de départ.
    pub start: i64,
    /// Cadence réelle (23.976, 25…).
    pub rate: f64,
}

impl TcCtx {
    pub fn tc(&self, frame: i64) -> String {
        self.base.format(self.start + frame)
    }

    pub fn event(&self, check: &str, severity: Severity, a: i64, b: i64, label: impl Into<String>, detail: impl Into<String>) -> Event {
        Event { start_frame: a, end_frame: b, tc_in: self.tc(a), tc_out: self.tc(b), ..Event::whole(check, severity, label, detail) }
    }

    /// Événement qui concerne le fichier entier (pas de position).
    pub fn whole(&self, check: &str, severity: Severity, label: impl Into<String>, detail: impl Into<String>) -> Event {
        Event::whole(check, severity, label, detail)
    }

    pub fn frame_of_seconds(&self, s: f64) -> i64 {
        (s * self.rate).round() as i64
    }
}

impl Event {
    /// Événement sans position (fichier entier), sans piste ni vignette : la base de tous les
    /// événements, complétée ensuite (`TcCtx::event` pour une position).
    pub fn whole(check: &str, severity: Severity, label: impl Into<String>, detail: impl Into<String>) -> Event {
        Event {
            check: check.into(),
            severity,
            start_frame: -1,
            end_frame: -1,
            tc_in: String::new(),
            tc_out: String::new(),
            label: label.into(),
            detail: detail.into(),
            experimental: false,
            track: None,
            channel: None,
            thumbnail: None,
            id: 0,
            ignored: false,
            occurrences: Vec::new(),
            area: None,
        }
    }

    /// Clé stable d'un événement, pour retrouver ce que l'utilisateur a ignoré quand le fichier
    /// est analysé de nouveau : même contrôle, même position, même piste, même libellé.
    pub fn key(&self) -> String {
        format!("{}|{}|{}|{}|{}", self.check, self.start_frame, self.end_frame, self.track.unwrap_or(0), self.label)
    }

    pub fn experimental(mut self) -> Self {
        self.experimental = true;
        self
    }
}

/// Regroupe des images signalées en plages continues (tolérance `gap` images entre deux).
pub fn runs(frames: &[i64], gap: i64) -> Vec<(i64, i64)> {
    let mut out: Vec<(i64, i64)> = Vec::new();
    for &f in frames {
        match out.last_mut() {
            Some((_, e)) if f - *e <= gap + 1 => *e = f,
            _ => out.push((f, f)),
        }
    }
    out
}

/// Réunit les événements identiques et rapprochés (même contrôle, même libellé, même sévérité,
/// même piste, séparés d'au plus `gap` images) en un seul, qui couvre toute la plage et garde
/// la position de chaque occurrence. Les événements doivent être triés par image de début.
pub fn group(events: Vec<Event>, gap: i64, ctx: &TcCtx) -> Vec<Event> {
    let mut out: Vec<Event> = Vec::new();
    for e in events {
        // Une cadence couvre déjà son plan, avec ses occurrences : pas de regroupement.
        let shot_wide = e.check == "temporal.cadence" || e.check == "temporal.dropped_cadence";
        let same = |g: &Event| {
            !shot_wide
                && g.start_frame >= 0 && e.start_frame >= 0 && g.check == e.check && g.label == e.label && g.severity == e.severity && g.track == e.track && g.channel == e.channel && g.experimental == e.experimental && e.start_frame - g.end_frame <= gap
        };
        match out.iter_mut().rev().find(|g| same(g)) {
            Some(g) => {
                if g.occurrences.is_empty() {
                    g.occurrences.push((g.start_frame, g.end_frame));
                }
                g.occurrences.push((e.start_frame, e.end_frame));
                // Zone : la plus large de chaque côté, pour couvrir toutes les occurrences.
                if let (Some(a), Some(b)) = (g.area.as_mut(), e.area) {
                    for (x, y) in a.iter_mut().zip(b) {
                        *x = (*x).max(y);
                    }
                }
                g.end_frame = g.end_frame.max(e.end_frame);
                g.tc_out = ctx.tc(g.end_frame);
                let first: Vec<String> = g.occurrences.iter().take(6).map(|(a, _)| ctx.tc(*a)).collect();
                g.detail = format!("{} occurrences: {}{}", g.occurrences.len(), first.join(", "), if g.occurrences.len() > 6 { "…" } else { "" });
            }
            None => out.push(e),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regroupement_des_evenements_repetes() {
        let ctx = TcCtx { base: TcBase { fps: 25, drop: false }, start: 0, rate: 25.0 };
        let ev = |a: i64, label: &str| ctx.event("temporal.repeat", Severity::Warning, a, a + 1, label, "d");
        let g = group(vec![ev(100, "Irregular cadence"), ev(140, "Irregular cadence"), ev(150, "Repeated frame"), ev(200, "Irregular cadence"), ev(900, "Irregular cadence")], 75, &ctx);
        // 100, 140 et 200 réunis ; l'événement différent et l'événement lointain restent seuls.
        assert_eq!(g.len(), 3);
        assert_eq!((g[0].start_frame, g[0].end_frame, g[0].occurrences.len()), (100, 201, 3));
        assert!(g[0].detail.starts_with("3 occurrences"));
        assert!(g[1].occurrences.is_empty() && g[2].start_frame == 900);
    }

    #[test]
    fn evenements_sans_position_jamais_regroupes() {
        let ctx = TcCtx { base: TcBase { fps: 25, drop: false }, start: 0, rate: 25.0 };
        let g = group(vec![ctx.whole("log", Severity::Warning, "x", ""), ctx.whole("log", Severity::Warning, "x", "")], 75, &ctx);
        assert_eq!(g.len(), 2);
    }
}
