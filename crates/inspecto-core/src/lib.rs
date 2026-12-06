//! Moteur d'analyse d'inspecto : lecture des fichiers, mesures, détecteurs, événements, rapport.
//!
//! Le décodage passe par FFmpeg (processus externe). Les détecteurs ne voient que des images en
//! niveaux de gris, des mesures ou des échantillons audio, jamais le format d'origine : une autre
//! source d'images (SDK caméra) pourra s'ajouter sans toucher aux détecteurs.

pub mod analyze;
pub mod audio;
pub mod borders;
pub mod compare;
pub mod control;
pub mod event;
pub mod pdf;
pub mod preset;
pub mod frames;
pub mod loudness;
pub mod spec;
pub mod probe;
pub mod profile;
pub mod report;
pub mod faces;
pub mod sharpness;
pub mod stats;
pub mod stream;
pub mod temporal;
pub mod timecode;
pub mod tools;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
