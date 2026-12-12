//! Estimation du temps restant pendant l'analyse : pour le fichier en cours (d'après son
//! avancement) et pour tout le lot (d'après la vitesse observée, en pixels d'image par seconde).
//! Le temps en pause n'est pas compté.

use std::time::{Duration, Instant};

/// Temps d'analyse écoulé, pauses retirées.
#[derive(Clone, Copy)]
pub struct Clock {
    start: Instant,
    paused: Duration,
    since: Option<Instant>,
}

impl Clock {
    pub fn new(paused: bool) -> Clock {
        let now = Instant::now();
        Clock { start: now, paused: Duration::ZERO, since: paused.then_some(now) }
    }

    pub fn pause(&mut self) {
        if self.since.is_none() {
            self.since = Some(Instant::now());
        }
    }

    pub fn resume(&mut self) {
        if let Some(t) = self.since.take() {
            self.paused += t.elapsed();
        }
    }

    /// Secondes d'analyse effective.
    pub fn active(&self) -> f64 {
        let pause = self.paused + self.since.map(|t| t.elapsed()).unwrap_or_default();
        (self.start.elapsed().saturating_sub(pause)).as_secs_f64()
    }
}

/// Avancement minimal et temps minimal avant d'oser une estimation : au tout début, la vitesse
/// n'est pas encore représentative (démarrage de FFmpeg, premières images).
const MIN_PROGRESS: f64 = 0.02;
const MIN_ACTIVE: f64 = 5.0;

/// Temps restant du fichier en cours : la vitesse moyenne depuis son début.
pub fn file_left(progress: f32, active: f64) -> Option<f64> {
    let p = progress as f64;
    ((MIN_PROGRESS..1.0).contains(&p) && active >= MIN_ACTIVE).then(|| active * (1.0 - p) / p)
}

/// Travail déjà fait sur le lot : quantité (pixels d'image) et temps d'analyse effectif des
/// fichiers terminés dont la quantité est connue.
#[derive(Clone, Copy, Default)]
pub struct Done {
    pub work: f64,
    pub active: f64,
}

/// Temps restant du lot : le fichier en cours, plus les fichiers suivants à la vitesse observée
/// (fichiers terminés, ou à défaut le fichier en cours). None si un fichier suivant a une
/// quantité inconnue ou si la vitesse n'est pas encore connue.
pub fn batch_left(current_left: Option<f64>, done: Done, current: (Option<f64>, f32, f64), pending: &[Option<f64>]) -> Option<f64> {
    let left = current_left?;
    if pending.is_empty() {
        return Some(left);
    }
    let (work, progress, active) = current;
    let speed = if done.work > 0.0 && done.active > 0.0 {
        done.work / done.active
    } else {
        let w = work?;
        (progress as f64 >= MIN_PROGRESS && active >= MIN_ACTIVE).then(|| w * progress as f64 / active)?
    };
    let rest: f64 = pending.iter().map(|w| w.map(|w| w / speed)).sum::<Option<f64>>()?;
    Some(left + rest)
}

/// Durée lisible : « < 1 min », « 12 min », « 1 h 05 », avec des espaces insécables.
pub fn format(secs: f64) -> String {
    let min = (secs / 60.0).ceil() as u64;
    if secs < 60.0 {
        return "<\u{a0}1\u{a0}min".into();
    }
    if min < 60 {
        return format!("{min}\u{a0}min");
    }
    format!("{}\u{a0}h\u{a0}{:02}", min / 60, min % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fichier_en_cours() {
        assert_eq!(file_left(0.01, 60.0), None, "trop tôt");
        assert_eq!(file_left(0.5, 2.0), None, "trop tôt");
        assert_eq!(file_left(0.25, 60.0), Some(180.0));
        assert_eq!(file_left(1.0, 60.0), None);
    }

    #[test]
    fn lot() {
        // Vitesse des fichiers terminés : 1000 unités en 10 s.
        let done = Done { work: 1000.0, active: 10.0 };
        assert_eq!(batch_left(Some(30.0), done, (Some(500.0), 0.5, 5.0), &[Some(2000.0), Some(100.0)]), Some(30.0 + 21.0));
        // Pas encore de fichier terminé : vitesse du fichier en cours (250 unités en 10 s).
        assert_eq!(batch_left(Some(10.0), Done::default(), (Some(500.0), 0.5, 10.0), &[Some(500.0)]), Some(30.0));
        // Quantité inconnue : pas d'estimation globale.
        assert_eq!(batch_left(Some(10.0), done, (Some(500.0), 0.5, 10.0), &[None]), None);
        // Dernier fichier : le temps du fichier.
        assert_eq!(batch_left(Some(10.0), done, (None, 0.5, 10.0), &[]), Some(10.0));
    }

    #[test]
    fn affichage() {
        assert_eq!(format(30.0), "<\u{a0}1\u{a0}min");
        assert_eq!(format(61.0), "2\u{a0}min");
        assert_eq!(format(3600.0), "1\u{a0}h\u{a0}00");
        assert_eq!(format(3725.0), "1\u{a0}h\u{a0}03");
    }

    #[test]
    fn pause_non_comptee() {
        let mut c = Clock::new(false);
        c.pause();
        std::thread::sleep(Duration::from_millis(30));
        assert!(c.active() < 0.02);
        c.resume();
        let mut p = Clock::new(true);
        std::thread::sleep(Duration::from_millis(20));
        assert!(p.active() < 0.015);
        p.resume();
    }
}
