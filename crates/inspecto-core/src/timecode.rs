//! Conversion timecode <-> numéro d'image.
//!
//! Base entière (24, 25, 30, 50, 60). Le drop-frame s'applique aux bases 30 et 60
//! quand le fichier l'annonce (séparateur `;`).

use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct TcBase {
    pub fps: u32,
    pub drop: bool,
}

impl TcBase {
    /// Base timecode déduite d'une cadence réelle (23.976 -> 24, 29.97 -> 30).
    pub fn from_rate(rate: f64, drop: bool) -> TcBase {
        let fps = rate.round().max(1.0) as u32;
        TcBase {
            fps,
            drop: drop && fps % 30 == 0,
        }
    }

    fn drop_per_min(&self) -> i64 {
        if self.drop {
            (self.fps / 15) as i64
        } else {
            0
        }
    }

    pub fn parse(&self, tc: &str) -> Option<i64> {
        let parts: Vec<i64> = tc
            .trim()
            .split(|c| c == ':' || c == ';' || c == '.')
            .map(|p| p.parse().ok())
            .collect::<Option<_>>()?;
        if parts.len() != 4 {
            return None;
        }
        let (h, m, s, f) = (parts[0], parts[1], parts[2], parts[3]);
        let fps = self.fps as i64;
        let total_min = h * 60 + m;
        let nominal = ((h * 3600 + m * 60 + s) * fps) + f;
        let d = self.drop_per_min();
        Some(nominal - d * (total_min - total_min / 10))
    }

    pub fn format(&self, frames: i64) -> String {
        let fps = self.fps as i64;
        let mut n = frames.max(0);
        let d = self.drop_per_min();
        if d > 0 {
            let per_10min = fps * 600 - d * 9;
            let per_min = fps * 60 - d;
            let tens = n / per_10min;
            let rem = n % per_10min;
            n += d * 9 * tens;
            if rem >= d {
                n += d * ((rem - d) / per_min);
            }
        }
        let f = n % fps;
        let s = (n / fps) % 60;
        let m = (n / (fps * 60)) % 60;
        let h = n / (fps * 3600);
        let sep = if self.drop { ';' } else { ':' };
        format!("{h:02}:{m:02}:{s:02}{sep}{f:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_drop_aller_retour() {
        let b = TcBase { fps: 25, drop: false };
        assert_eq!(b.parse("00:01:22:16"), Some(82 * 25 + 16));
        assert_eq!(b.format(2066), "00:01:22:16");
    }

    #[test]
    fn drop_frame_minute_sans_dizaine() {
        let b = TcBase { fps: 30, drop: true };
        // 00:01:00;02 est la première image de la minute 1 en drop-frame.
        assert_eq!(b.parse("00:01:00;02"), Some(1800));
        assert_eq!(b.format(1800), "00:01:00;02");
        assert_eq!(b.format(17982), "00:10:00;00");
    }
}
