//! Pause et arrêt d'une analyse en cours, partagés entre l'interface et les passes.
//!
//! La pause est obtenue en cessant de lire la sortie de FFmpeg : son tuyau se remplit et
//! FFmpeg se bloque de lui-même, sans signal système (même comportement sur Mac et Windows).
//! Les passes courtes qui ne lisent pas image par image (loudness, phase, débit) finissent
//! leur travail en cours.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Default)]
pub struct Control {
    cancel: AtomicBool,
    pause: AtomicBool,
}

impl Control {
    pub fn new() -> Control {
        Control::default()
    }

    /// Remet à zéro avant une nouvelle analyse.
    pub fn reset(&self) {
        self.cancel.store(false, Ordering::Relaxed);
        self.pause.store(false, Ordering::Relaxed);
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
