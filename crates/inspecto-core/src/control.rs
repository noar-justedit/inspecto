//! Pause et arrêt d'une analyse en cours, partagés entre l'interface et les passes.
//!
//! La pause est obtenue en cessant de lire la sortie de FFmpeg : son tuyau se remplit et
//! FFmpeg se bloque de lui-même, sans signal système (même comportement sur Mac et Windows).
//! Pour la passe image, c'est immédiat (une image remplit le tuyau). Pour les passes qui
//! n'écrivent qu'une ligne par image ou par seconde (types d'images, entrelacement, phase), le
//! processus continue jusqu'à ce que son tuyau soit plein (quelques minutes). Les passes qui
//! n'écrivent rien en cours de route (loudness) finissent leur travail.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

#[derive(Default)]
pub struct Control {
    cancel: AtomicBool,
    pause: AtomicBool,
    /// Étape en cours une fois les lectures finies (texte anglais, traduit par l'interface) :
    /// l'avancement est à 100 % mais l'analyse continue (visages, classement, mesures).
    stage: std::sync::Mutex<&'static str>,
}

impl Control {
    pub fn new() -> Control {
        Control::default()
    }

    /// Remet à zéro avant une nouvelle analyse.
    pub fn reset(&self) {
        self.cancel.store(false, Ordering::Relaxed);
        self.pause.store(false, Ordering::Relaxed);
        self.set_stage("");
    }

    pub fn set_stage(&self, s: &'static str) {
        *self.stage.lock().unwrap() = s;
    }

    pub fn stage(&self) -> &'static str {
        *self.stage.lock().unwrap()
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn set_paused(&self, on: bool) {
        self.pause.store(on, Ordering::Relaxed);
    }

    pub fn paused(&self) -> bool {
        self.pause.load(Ordering::Relaxed)
    }

    /// Point d'arrêt d'une boucle de lecture : attend tant que l'analyse est en pause, puis
    /// renvoie `true` si elle a été arrêtée.
    pub fn stop_point(&self) -> bool {
        while self.paused() && !self.cancelled() {
            std::thread::sleep(Duration::from_millis(50));
        }
        self.cancelled()
    }
}

/// Avancement d'une passe : position lue (en secondes du fichier) sur la durée totale.
/// La barre de progression suit la passe la plus en retard.
pub struct Meter {
    total: f64,
    pos: AtomicU64,
}

impl Meter {
    pub fn new(total: f64) -> Meter {
        Meter { total, pos: AtomicU64::new(0f64.to_bits()) }
    }

    /// Position atteinte, en secondes.
    pub fn at(&self, seconds: f64) {
        if seconds.is_finite() {
            self.pos.store(seconds.to_bits(), Ordering::Relaxed);
        }
    }

    /// Position atteinte, en secondes.
    pub fn position(&self) -> f64 {
        f64::from_bits(self.pos.load(Ordering::Relaxed))
    }

    /// Durée totale de la passe, en secondes.
    pub fn total(&self) -> f64 {
        self.total
    }

    /// Passe terminée.
    pub fn done(&self) {
        self.at(self.total);
    }

    /// Part faite, de 0 à 1.
    pub fn fraction(&self) -> f32 {
        if self.total <= 0.0 {
            return 0.0;
        }
        (f64::from_bits(self.pos.load(Ordering::Relaxed)) / self.total).clamp(0.0, 1.0) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Instant;

    #[test]
    fn pause_bloque_puis_reprend() {
        let c = Arc::new(Control::new());
        c.set_paused(true);
        let c2 = c.clone();
        let t = std::thread::spawn(move || {
            let t0 = Instant::now();
            let stopped = c2.stop_point();
            (stopped, t0.elapsed())
        });
        std::thread::sleep(Duration::from_millis(300));
        c.set_paused(false);
        let (stopped, waited) = t.join().unwrap();
        assert!(!stopped && waited >= Duration::from_millis(250));
    }

    #[test]
    fn arret_pendant_la_pause() {
        let c = Control::new();
        c.set_paused(true);
        c.cancel();
        assert!(c.stop_point());
    }
}
