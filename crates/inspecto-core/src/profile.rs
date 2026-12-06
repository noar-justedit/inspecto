//! Catalogue des contrôles et profils prêts à l'emploi (Rushes, Master).
//!
//! Un profil = contrôles activés + réglages des seuils. Les réglages par défaut dépendent du
//! profil (Rushes ou Master) ; l'utilisateur peut les changer contrôle par contrôle.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProfileKind {
    Rushes,
    Master,
}

pub struct CheckDef {
    pub id: &'static str,
    pub group: &'static str,
    pub label: &'static str,
    pub label_fr: &'static str,
    /// Description d'une ligne, affichée au survol.
    pub description: &'static str,
    pub description_fr: &'static str,
    pub experimental: bool,
    pub rushes: bool,
    pub master: bool,
}

#[allow(clippy::too_many_arguments)]
const fn c(
    id: &'static str,
    group: &'static str,
    label: &'static str,
    label_fr: &'static str,
    description: &'static str,
    description_fr: &'static str,
    experimental: bool,
    rushes: bool,
    master: bool,
) -> CheckDef {
    CheckDef { id, group, label, label_fr, description, description_fr, experimental, rushes, master }
}

/// Liste complète des contrôles, dans l'ordre d'affichage.
pub const CATALOG: &[CheckDef] = &[
    c("decode", "File", "Decoding errors", "Erreurs de décodage", "Reads every frame and flags decoding errors or a file shorter than announced.", "Lit chaque image et signale les erreurs de décodage ou un fichier plus court qu'annoncé.", false, true, true),
    c("stream", "File", "Bitrate and frame types", "Débit et types d'image", "Bitrate second by second, and I/P/B frame types for long-GOP codecs.", "Débit seconde par seconde, et types d'image I/P/B pour les codecs à GOP.", false, true, true),
    c("spec", "File", "Delivery specification", "Spécifications de livraison", "Compares the file with the delivery spec of the profile: container, picture format, codec, audio layout.", "Compare le fichier à la spec de livraison du profil : conteneur, format d'image, codec, pistes audio.", false, false, false),
    c("timecode", "File", "Timecode consistency", "Cohérence du timecode", "Missing or invalid start timecode, drop-frame mismatch, duplicate files.", "TC de départ absent ou invalide, drop-frame incohérent, fichiers en double.", false, true, true),
    c("temporal", "Motion", "Repeated frames, freezes, cadence", "Images répétées, figées, cadence", "Frames identical to the previous one: freezes, 24-in-25 cadence, retimes.", "Images identiques à la précédente : arrêts sur image, cadence 24 dans 25, retimes.", false, true, true),
    c("single", "Motion", "Isolated frames and flashes", "Images isolées et flashs", "One frame unlike both neighbours: black, white, flat colour or foreign.", "Une image différente de ses deux voisines : noire, blanche, unie ou étrangère.", false, true, true),
    c("dropped", "Motion", "Dropped frames at regular intervals", "Images sautées à intervalle régulier", "Motion jumps at a steady interval, typical of 30 fps material in 25 fps.", "Sauts de mouvement réguliers, typiques d'un 30 i/s posé en 25.", true, true, true),
    c("interlace", "Motion", "Interlacing", "Entrelacement", "Combing in a progressive file, or a field order that does not match.", "Effet de peigne dans un fichier progressif, ou ordre de trames incohérent.", false, true, true),
    c("levels", "Picture", "Crushed blacks, clipped whites", "Noirs bouchés, blancs brûlés", "Large areas stuck at black or at peak white for a second or more.", "Grandes zones bloquées au noir ou au blanc pendant au moins une seconde.", false, true, true),
    c("legal", "Picture", "Broadcast legal range", "Plage légale broadcast", "Pixels outside 16-235 beyond the EBU R103 tolerance.", "Pixels hors 16-235 au-delà de la tolérance EBU R103.", false, false, true),
    c("saturation", "Picture", "Over-saturation", "Sursaturation", "Colour saturation above the broadcast limit.", "Saturation au-delà de la limite broadcast.", false, false, true),
    c("gamut", "Picture", "RGB gamut over / under", "Gamut RVB hors limites", "Colours that become illegal RGB values (below -5 % or above 105 %).", "Couleurs qui donnent un RVB illégal (sous -5 % ou au-dessus de 105 %).", false, false, true),
    c("bw", "Picture", "Black and white sections", "Passages en noir et blanc", "Sections without any colour information.", "Passages sans aucune information de couleur.", false, false, true),
    c("log", "Picture", "Log look (missing LUT?)", "Aspect log (LUT manquante ?)", "Flat, low-contrast, desaturated picture: log footage without a LUT?", "Image plate, peu contrastée et désaturée : rush log sans LUT ?", false, true, false),
    c("borders", "Picture", "Black borders, letterbox, rotation", "Bords noirs, letterbox, rotation", "Black edges from scaling, repositioning, letterbox or a slight rotation.", "Bords noirs dus à une mise à l'échelle, un recadrage, un letterbox ou une légère rotation.", false, false, true),
    c("letterbox", "Picture", "Letterbox size changes", "Variation de letterbox", "Black bars whose size changes during the programme (misplaced scope bars).", "Bandes noires dont la taille change en cours de programme (barres scope mal placées).", true, false, true),
    // Utile sur des transferts de bandes ; bruyant sur du graphisme (aplats) : décoché par défaut.
    c("vrep", "Picture", "Repeated lines (tape transfers)", "Lignes répétées (transferts de bandes)", "Lines identical to their neighbour: tape dropouts or line doubling.", "Lignes identiques à leur voisine : pertes de bande ou doublement de lignes.", false, false, false),
    c("sharpness", "Picture", "Loss of focus", "Perte de netteté", "No sharp area for several seconds within a shot, a shot soft from start to end, or a take softer than the other takes. Judged on the sharpest area of the picture: an intentionally soft background does not count.", "Aucune zone nette pendant plusieurs secondes dans un plan, plan mou d'un bout à l'autre, ou prise plus molle que les autres. Jugé sur la zone la plus nette de l'image : un arrière-plan flou volontaire ne compte pas.", true, true, false),
    c("faces", "Picture", "Soft face", "Visage flou", "A face (eyes) clearly softer than another area of the picture for several seconds: focus on the background? Frontal faces only, one picture per second.", "Un visage (les yeux) nettement plus flou qu'une autre zone de l'image pendant plusieurs secondes : point sur le fond ? Visages de face seulement, une image par seconde.", true, true, false),
    c("upscale", "Picture", "Upscaled picture", "Image agrandie (upscale)", "Very little fine detail for the resolution: enlarged from a smaller size.", "Très peu de détail fin pour la définition : image agrandie.", true, false, true),
    c("audio_levels", "Audio", "Peaks, clipping, DC offset", "Crêtes, saturation, décalage DC", "Peak and RMS levels, samples at full scale, constant DC offset.", "Niveaux crête et RMS, échantillons à pleine échelle, décalage DC constant.", false, true, true),
    c("silence", "Audio", "Silence and muted tracks", "Silences et pistes muettes", "Long silences, and tracks with no signal at all.", "Longs silences, et pistes sans aucun signal.", false, false, true),
    c("dropouts", "Audio", "Audio dropouts", "Coupures audio", "Short holes (100 to 500 ms) in a signal present before and after.", "Trous courts (100 à 500 ms) dans un signal présent avant et après.", false, true, true),
    c("phase", "Audio", "Phase (stereo)", "Phase (stéréo)", "Left and right channels in opposition for 2 seconds or more.", "Canaux gauche et droit en opposition pendant au moins 2 secondes.", false, false, true),
    c("true_peak", "Audio", "True peak", "True peak", "Inter-sample peaks above the limit, located on the timeline (4x oversampling, ITU-R BS.1770).", "Crêtes inter-échantillons au-dessus de la limite, situées sur la timeline (suréchantillonnage 4x, ITU-R BS.1770).", false, false, true),
    c("loudness", "Audio", "Loudness", "Loudness", "Integrated loudness, range and short-term against the chosen standard (ITU-R BS.1770 measurement).", "Loudness intégrée, plage et short-term par rapport à la norme choisie (mesure ITU-R BS.1770).", false, false, true),
    c("tone", "Audio", "Test tone", "Son seul (bip, mire)", "A steady sine tone (line-up beep, bars and tone).", "Son sinusoïdal stable (bip de calage, mire et 1 kHz).", false, false, true),
    c("compare", "Reference", "Compare with source file", "Comparaison avec la source", "Picture difference with a source file, frame by frame (PSNR, SSIM).", "Différence d'image avec un fichier source, image par image (PSNR, SSIM).", false, false, false),
];

pub fn def(id: &str) -> Option<&'static CheckDef> {
    CATALOG.iter().find(|d| d.id == id)
}

/// Sens d'un réglage pour la sensibilité : la valeur qui rend le contrôle plus sensible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sense {
    /// Une valeur plus haute signale plus de défauts.
    Higher,
    /// Une valeur plus basse signale plus de défauts.
    Lower,
    /// Valeur de norme (cible de loudness…) : la sensibilité n'y touche pas.
    Fixed,
}

/// Écart entre Normale et Faible / Élevée pour un réglage.
#[derive(Clone, Copy, Debug)]
pub enum Step {
    /// Multiplie ou divise par ce facteur.
    Mul(f64),
    /// Ajoute ou retranche cette valeur (niveaux en dB, luminance…).
    Add(f64),
}

/// Réglage d'un contrôle. **Seul endroit où un seuil de détection est déclaré** : les
/// détecteurs lisent la valeur par `Profile::v(id)`.
pub struct ParamDef {
    pub id: &'static str,
    /// Contrôle du catalogue auquel le réglage appartient.
    pub check: &'static str,
    pub label: &'static str,
    pub label_fr: &'static str,
    pub unit: &'static str,
    pub decimals: usize,
    pub min: f64,
    pub max: f64,
    pub rushes: f64,
    pub master: f64,
    pub sense: Sense,
    pub step: Step,
}

#[allow(clippy::too_many_arguments)]
const fn pd(
    id: &'static str,
    check: &'static str,
    label: &'static str,
    label_fr: &'static str,
    unit: &'static str,
    decimals: usize,
    (min, max): (f64, f64),
    (rushes, master): (f64, f64),
    sense: Sense,
    step: Step,
) -> ParamDef {
    ParamDef { id, check, label, label_fr, unit, decimals, min, max, rushes, master, sense, step }
}

use Sense::{Fixed, Higher, Lower};
use Step::{Add, Mul};

/// Tous les réglages, dans l'ordre d'affichage.
pub const PARAMS: &[ParamDef] = &[
    pd("temporal.tolerance", "temporal", "Difference tolerance", "Tolérance de différence", "%", 0, (10.0, 1000.0), (100.0, 100.0), Higher, Mul(1.5)),
    pd("temporal.hold_frames", "temporal", "Minimum hold", "Arrêt sur image minimal", "frames", 0, (2.0, 250.0), (5.0, 5.0), Lower, Mul(1.5)),
    pd("single.cut_factor", "single", "Contrast with neighbours", "Écart avec les voisines", "×", 2, (1.0, 10.0), (1.75, 1.75), Lower, Mul(1.25)),
    pd("single.dark_luma", "single", "Black frame up to", "Image noire jusqu'à", "luma", 0, (0.0, 64.0), (8.0, 8.0), Higher, Add(4.0)),
    pd("single.bright_luma", "single", "White frame from", "Image blanche à partir de", "luma", 0, (128.0, 255.0), (220.0, 220.0), Lower, Add(10.0)),
    pd("dropped.spike_factor", "dropped", "Jump above local median", "Saut au-dessus de la médiane", "×", 2, (1.05, 10.0), (1.5, 1.5), Lower, Mul(1.2)),
    pd("interlace.ratio", "interlace", "Frames with combing", "Images avec effet de peigne", "%", 0, (1.0, 100.0), (30.0, 30.0), Lower, Mul(1.5)),
    pd("levels.min_s", "levels", "Minimum duration", "Durée minimale", "s", 2, (0.04, 60.0), (1.0, 0.2), Lower, Mul(2.0)),
    pd("legal.ratio", "legal", "Pixels out of range", "Pixels hors plage", "%", 2, (0.01, 100.0), (1.0, 1.0), Lower, Mul(2.0)),
    pd("legal.min_s", "legal", "Minimum duration", "Durée minimale", "s", 2, (0.04, 60.0), (1.0, 0.2), Lower, Mul(2.0)),
    pd("saturation.max", "saturation", "Saturation limit", "Limite de saturation", "", 0, (20.0, 255.0), (118.0, 118.0), Lower, Mul(1.15)),
    pd("saturation.min_s", "saturation", "Minimum duration", "Durée minimale", "s", 2, (0.04, 60.0), (1.0, 0.2), Lower, Mul(2.0)),
    pd("gamut.ratio", "gamut", "Pixels out of gamut", "Pixels hors gamut", "%", 2, (0.01, 100.0), (1.0, 1.0), Lower, Mul(2.0)),
    pd("gamut.min_s", "gamut", "Minimum duration", "Durée minimale", "s", 2, (0.04, 60.0), (1.0, 0.2), Lower, Mul(2.0)),
    pd("bw.min_s", "bw", "Minimum duration", "Durée minimale", "s", 2, (0.04, 60.0), (1.0, 1.0), Lower, Mul(2.0)),
    pd("vrep.ratio", "vrep", "Repeated lines from", "Lignes répétées à partir de", "%", 0, (5.0, 94.0), (40.0, 40.0), Lower, Mul(1.3)),
    pd("sharpness.drop", "sharpness", "Soft below", "Mou en dessous de", "%", 0, (5.0, 95.0), (45.0, 45.0), Higher, Mul(1.3)),
    pd("sharpness.min_s", "sharpness", "Minimum duration", "Durée minimale", "s", 1, (0.5, 60.0), (3.0, 3.0), Lower, Mul(2.0)),
    // Mesuré sur une photo réduite en 1080p : nette 1,48 ; flou de 1,5 px 0,22 ; 2,5 px 0,05 (0,10
    // avec du grain) ; 4 px 0,015 (0,09 avec du grain). 0,12 : seulement les plans franchement mous.
    pd("sharpness.global_min", "sharpness", "Whole shot soft below", "Plan entier mou sous", "", 3, (0.0, 1.0), (0.12, 0.12), Higher, Mul(1.5)),
    pd("faces.ratio", "faces", "Face softer than", "Visage plus flou que", "%", 0, (5.0, 95.0), (35.0, 35.0), Higher, Mul(1.3)),
    pd("faces.min_s", "faces", "Minimum duration", "Durée minimale", "s", 1, (1.0, 60.0), (3.0, 3.0), Lower, Mul(2.0)),
    pd("upscale.ratio", "upscale", "Detail ratio below", "Rapport de détail sous", "", 2, (0.05, 0.9), (0.28, 0.28), Higher, Mul(1.2)),
    pd("audio_levels.dc", "audio_levels", "DC offset above", "Décalage DC au-dessus de", "", 3, (0.001, 0.5), (0.01, 0.01), Lower, Mul(2.0)),
    pd("silence.level", "silence", "Silence below", "Silence sous", "dBFS", 0, (-120.0, -20.0), (-60.0, -60.0), Higher, Add(6.0)),
    pd("silence.min_s", "silence", "Minimum duration", "Durée minimale", "s", 1, (0.1, 600.0), (5.0, 2.0), Lower, Mul(2.0)),
    pd("silence.muted", "silence", "Muted track below", "Piste muette sous", "dBFS", 0, (-120.0, -20.0), (-70.0, -70.0), Higher, Add(6.0)),
    pd("dropouts.level", "dropouts", "Gap below", "Trou sous", "dBFS", 0, (-120.0, -20.0), (-70.0, -70.0), Higher, Add(6.0)),
    pd("dropouts.max_ms", "dropouts", "Longest gap", "Trou le plus long", "ms", 0, (100.0, 5000.0), (500.0, 500.0), Higher, Mul(2.0)),
    pd("phase.correlation", "phase", "Correlation below", "Corrélation sous", "", 2, (-1.0, 0.9), (-0.3, -0.3), Higher, Add(0.15)),
    pd("phase.min_s", "phase", "Minimum duration", "Durée minimale", "s", 1, (0.5, 60.0), (2.0, 2.0), Lower, Mul(2.0)),
    pd("loudness.target", "loudness", "Target", "Cible", "LUFS", 1, (-40.0, -5.0), (-23.0, -23.0), Fixed, Add(0.0)),
    pd("loudness.tolerance", "loudness", "Tolerance", "Tolérance", "LU", 1, (0.1, 10.0), (1.0, 1.0), Fixed, Add(0.0)),
    pd("loudness.short_term_max", "loudness", "Short-term max (0 = off)", "Short-term max (0 = aucun)", "LUFS", 1, (-40.0, 0.0), (0.0, 0.0), Fixed, Add(0.0)),
    pd("loudness.lra_max", "loudness", "LRA max (0 = off)", "LRA max (0 = aucun)", "LU", 0, (0.0, 50.0), (0.0, 0.0), Fixed, Add(0.0)),
    pd("loudness.lra_min", "loudness", "LRA advised min (0 = off)", "LRA min conseillé (0 = aucun)", "LU", 0, (0.0, 20.0), (0.0, 0.0), Fixed, Add(0.0)),
    pd("true_peak.max", "true_peak", "True peak max", "True peak max", "dBTP", 1, (-10.0, 0.0), (-2.0, -2.0), Fixed, Add(0.0)),
    pd("letterbox.tolerance", "letterbox", "Bar size change above", "Écart de taille au-dessus de", "px", 0, (2.0, 200.0), (4.0, 4.0), Lower, Mul(2.0)),
    pd("letterbox.min_s", "letterbox", "Minimum duration", "Durée minimale", "s", 2, (0.04, 60.0), (0.2, 0.2), Lower, Mul(2.0)),
    pd("tone.min_s", "tone", "Minimum duration", "Durée minimale", "s", 1, (0.2, 60.0), (1.0, 1.0), Lower, Mul(2.0)),
    pd("compare.psnr", "compare", "PSNR below", "PSNR sous", "dB", 1, (10.0, 80.0), (35.0, 35.0), Higher, Add(5.0)),
];

pub fn param(id: &str) -> Option<&'static ParamDef> {
    PARAMS.iter().find(|d| d.id == id)
}

pub fn params_of(check: &str) -> impl Iterator<Item = &'static ParamDef> + '_ {
    PARAMS.iter().filter(move |d| d.check == check)
}

/// Sensibilité d'un contrôle : trois préréglages, ou valeurs personnalisées.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sensitivity {
    Low,
    Normal,
    High,
    Custom,
}

impl ParamDef {
    pub fn default_for(&self, kind: ProfileKind) -> f64 {
        match kind {
            ProfileKind::Rushes => self.rushes,
            ProfileKind::Master => self.master,
        }
    }

    /// Valeur du préréglage `s` (Normal = valeur par défaut du profil).
    pub fn preset(&self, kind: ProfileKind, s: Sensitivity) -> f64 {
        let d = self.default_for(kind);
        let dir = match (s, self.sense) {
            (Sensitivity::Normal | Sensitivity::Custom, _) | (_, Fixed) => 0.0,
            (Sensitivity::High, Higher) | (Sensitivity::Low, Lower) => 1.0,
            _ => -1.0,
        };
        let v = match self.step {
            Mul(f) => d * f.powf(dir),
            Add(x) => d + x * dir,
        };
        self.round(v.clamp(self.min, self.max))
    }

    pub fn round(&self, v: f64) -> f64 {
        let k = 10f64.powi(self.decimals as i32);
        (v * k).round() / k
    }
}

/// Événement du détecteur → contrôle du catalogue qui l'a produit (le détecteur temporel
/// sert trois contrôles ; les autres détecteurs portent déjà l'identifiant du catalogue).
pub fn check_of(event_check: &str) -> &str {
    match event_check {
        "temporal.single_frame" | "temporal.micro_shot" => "single",
        "temporal.dropped_cadence" => "dropped",
        c if c.starts_with("temporal.") => "temporal",
        c => c,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub kind: ProfileKind,
    pub enabled: BTreeSet<String>,
    /// Réglages modifiés (identifiant → valeur). Un réglage absent vaut sa valeur par défaut.
    #[serde(default)]
    pub values: BTreeMap<String, f64>,
    /// Norme de loudness choisie (identifiant de `loudness::STANDARDS`). Elle ne vaut que tant
    /// que les réglages ont les valeurs de la norme (voir `standard`).
    #[serde(default)]
    pub standard: Option<String>,
    /// Spec de livraison comparée au fichier par le contrôle « spec ».
    #[serde(default)]
    pub spec: Option<crate::spec::DeliverySpec>,
}

impl Profile {
    pub fn new(kind: ProfileKind) -> Profile {
        let enabled = CATALOG
            .iter()
            .filter(|d| match kind {
                ProfileKind::Rushes => d.rushes,
                ProfileKind::Master => d.master,
            })
            .map(|d| d.id.to_string())
            .collect();
        Profile { kind, enabled, values: BTreeMap::new(), standard: None, spec: None }
    }

    /// Remplit les réglages de loudness et de true peak avec les valeurs d'une norme.
    pub fn apply_standard(&mut self, id: &str) {
        let Some(s) = crate::loudness::standard(id) else { return };
        for (k, v) in crate::loudness::values(s) {
            self.set_value(k, v);
        }
        self.standard = Some(id.to_string());
    }

    /// Norme en vigueur : celle choisie, tant qu'aucun de ses réglages n'a été modifié.
    pub fn standard(&self) -> Option<&'static crate::loudness::Standard> {
        let s = crate::loudness::standard(self.standard.as_deref()?)?;
        crate::loudness::values(s).iter().all(|(k, v)| (self.v(k) - v).abs() < 1e-9).then_some(s)
    }

    /// Règles de loudness pour un programme de `duration_s` secondes.
    pub fn loudness_rules(&self, duration_s: f64) -> crate::loudness::Rules {
        let opt = |id: &str| Some(self.v(id)).filter(|v| *v != 0.0);
        let standard = self.standard();
        let mut r = crate::loudness::Rules {
            target: self.v("loudness.target"),
            tolerance: self.v("loudness.tolerance"),
            ceiling: false,
            short_term_max: opt("loudness.short_term_max"),
            lra_max: opt("loudness.lra_max"),
            lra_min: opt("loudness.lra_min"),
            standard,
        };
        if let Some(sf) = standard.and_then(|s| s.short_form).filter(|sf| duration_s <= sf.max_s) {
            r.ceiling = true;
            r.short_term_max = Some(sf.short_term_max);
            r.lra_max = None;
            r.lra_min = None;
        }
        r
    }

    pub fn on(&self, id: &str) -> bool {
        self.enabled.contains(id)
    }

    pub fn set(&mut self, id: &str, on: bool) {
        if on {
            self.enabled.insert(id.to_string());
        } else {
            self.enabled.remove(id);
        }
    }

    /// Valeur d'un réglage. Un identifiant inconnu est une erreur de programmation.
    pub fn v(&self, id: &str) -> f64 {
        let d = param(id).unwrap_or_else(|| panic!("unknown setting {id}"));
        self.values.get(id).copied().unwrap_or_else(|| d.default_for(self.kind))
    }

    /// Change un réglage (borné, arrondi). La valeur par défaut n'est pas stockée.
    pub fn set_value(&mut self, id: &str, v: f64) {
        let Some(d) = param(id) else { return };
        if !v.is_finite() {
            return;
        }
        let v = d.round(v.clamp(d.min, d.max));
        if (v - d.default_for(self.kind)).abs() < 1e-9 {
            self.values.remove(id);
        } else {
            self.values.insert(id.to_string(), v);
        }
    }

    pub fn sensitivity(&self, check: &str) -> Sensitivity {
        let ps: Vec<&ParamDef> = params_of(check).filter(|d| d.sense != Fixed).collect();
        for s in [Sensitivity::Normal, Sensitivity::Low, Sensitivity::High] {
            if params_of(check).all(|d| {
                let want = if d.sense == Fixed { d.default_for(self.kind) } else { d.preset(self.kind, s) };
                (self.v(d.id) - want).abs() < 1e-9
            }) && (s == Sensitivity::Normal || !ps.is_empty())
            {
                return s;
            }
        }
        Sensitivity::Custom
    }

    pub fn set_sensitivity(&mut self, check: &str, s: Sensitivity) {
        if s == Sensitivity::Custom {
            return;
        }
        for d in params_of(check) {
            let v = if d.sense == Fixed { d.default_for(self.kind) } else { d.preset(self.kind, s) };
            self.set_value(d.id, v);
        }
    }

    /// Le contrôle a des réglages différents des valeurs par défaut du profil.
    pub fn customised(&self, check: &str) -> bool {
        params_of(check).any(|d| self.values.contains_key(d.id))
    }

    /// Sévérité d'un écart de niveaux : erreur en livraison, information sur des rushes
    /// (un rush log ou sans LUT sort normalement de la plage légale).
    pub fn legal_severity(&self) -> crate::event::Severity {
        match self.kind {
            ProfileKind::Master => crate::event::Severity::Error,
            ProfileKind::Rushes => crate::event::Severity::Info,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profils_distincts() {
        let r = Profile::new(ProfileKind::Rushes);
        let m = Profile::new(ProfileKind::Master);
        assert!(r.on("sharpness") && !m.on("sharpness"));
        assert!(m.on("loudness") && !r.on("loudness"));
        assert!(!r.on("compare") && !m.on("compare"));
        // Retour de Manuel : sur un tournage, un silence n'est pas un défaut.
        assert!(!r.on("silence") && m.on("silence"));
        assert!(r.on("faces") && !m.on("faces"));
    }

    #[test]
    fn reglages_rattaches_au_catalogue() {
        for d in PARAMS {
            assert!(def(d.check).is_some(), "{} : contrôle inconnu", d.id);
            assert!(d.min <= d.rushes && d.rushes <= d.max && d.min <= d.master && d.master <= d.max, "{}", d.id);
        }
        let ids: BTreeSet<_> = PARAMS.iter().map(|d| d.id).collect();
        assert_eq!(ids.len(), PARAMS.len());
    }

    #[test]
    fn sensibilite() {
        let mut p = Profile::new(ProfileKind::Rushes);
        assert_eq!(p.sensitivity("silence"), Sensitivity::Normal);
        p.set_sensitivity("silence", Sensitivity::High);
        assert_eq!(p.sensitivity("silence"), Sensitivity::High);
        assert!(p.v("silence.level") > -60.0 && p.v("silence.min_s") < 5.0);
        p.set_value("silence.min_s", 3.3);
        assert_eq!(p.sensitivity("silence"), Sensitivity::Custom);
        p.set_sensitivity("silence", Sensitivity::Normal);
        assert!(p.values.is_empty());
        // Les valeurs d'une norme ne bougent pas avec la sensibilité.
        p.set_sensitivity("loudness", Sensitivity::Low);
        assert_eq!((p.v("loudness.target"), p.v("loudness.tolerance")), (-23.0, 1.0));
    }

    #[test]
    fn norme_de_loudness() {
        let mut p = Profile::new(ProfileKind::Master);
        assert!(p.standard().is_none());
        p.apply_standard("atsc_a85");
        assert_eq!((p.v("loudness.target"), p.v("loudness.tolerance"), p.v("true_peak.max")), (-24.0, 2.0, -2.0));
        assert_eq!(p.standard().map(|s| s.id), Some("atsc_a85"));
        // Un réglage modifié : la norme ne s'applique plus (« personnalisé »).
        p.set_value("loudness.target", -20.0);
        assert!(p.standard().is_none());
    }

    #[test]
    fn valeur_non_finie_refusee() {
        let mut p = Profile::new(ProfileKind::Master);
        p.set_value("legal.ratio", f64::NAN);
        assert_eq!(p.v("legal.ratio"), 1.0);
    }

    #[test]
    fn identifiants_uniques() {
        let ids: BTreeSet<_> = CATALOG.iter().map(|d| d.id).collect();
        assert_eq!(ids.len(), CATALOG.len());
    }
}
