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
    pub experimental: bool,
    /// Piste audio concernée (1 = première), pour les contrôles audio.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub track: Option<u32>,
    /// Vignette JPEG (base64), ajoutée au moment du rapport.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub thumbnail: Option<String>,
    /// Numéro de l'événement dans son fichier (1, 2, 3…), dans l'ordre du rapport.
    #[serde(default)]
    pub id: u32,
    /// Ignoré par l'utilisateur (faux positif) : hors verdict, listé à part dans le rapport.
    #[serde(default)]
    pub ignored: bool,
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
        Event {
            check: check.into(),
            severity,
            start_frame: a,
            end_frame: b,
            tc_in: self.tc(a),
            tc_out: self.tc(b),
            label: label.into(),
            detail: detail.into(),
            experimental: false,
            track: None,
            thumbnail: None,
            id: 0,
            ignored: false,
        }
    }

    /// Événement qui concerne le fichier entier (pas de position).
    pub fn whole(&self, check: &str, severity: Severity, label: impl Into<String>, detail: impl Into<String>) -> Event {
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
            thumbnail: None,
            id: 0,
            ignored: false,
        }
    }

    pub fn frame_of_seconds(&self, s: f64) -> i64 {
        (s * self.rate).round() as i64
    }
}

impl Event {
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
