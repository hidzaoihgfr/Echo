//! Horloge commune à toute l'application, en microsecondes. Sous Windows, c'est celle qui date les images de l'écran.

#[cfg(windows)]
pub fn now_us() -> i64 {
    use windows::Win32::System::Performance::QueryPerformanceCounter;
    let mut t = 0i64;
    unsafe {
        let _ = QueryPerformanceCounter(&mut t);
    }
    ticks_to_us(t)
}

/// Convertit une date de Windows (compteur de performance) en microsecondes.
#[cfg(windows)]
pub fn ticks_to_us(t: i64) -> i64 {
    use std::sync::OnceLock;
    use windows::Win32::System::Performance::QueryPerformanceFrequency;
    static F: OnceLock<i64> = OnceLock::new();
    let f = *F.get_or_init(|| {
        let mut f = 0i64;
        unsafe {
            let _ = QueryPerformanceFrequency(&mut f);
        }
        f.max(1)
    });
    ((t as i128) * 1_000_000 / (f as i128)) as i64
}

#[cfg(not(windows))]
pub fn now_us() -> i64 {
    use std::{sync::OnceLock, time::Instant};
    static T: OnceLock<Instant> = OnceLock::new();
    T.get_or_init(Instant::now).elapsed().as_micros() as i64
}

/// Décalage entre deux horloges, estimé comme le fait NTP : l'aller-retour le plus court est le plus fidèle.
#[derive(Default)]
pub struct Offset {
    /// (aller-retour, décalage, date de la mesure)
    samples: std::collections::VecDeque<(i64, i64, i64)>,
}

/// Au-delà, une mesure est oubliée : deux horloges dérivent lentement l'une par rapport à l'autre.
const KEEP_US: i64 = 60_000_000;

impl Offset {
    /// `sent`, `received` : horloge locale. `remote` : horloge de l'autre PC, lue entre les deux.
    pub fn add(&mut self, sent: i64, remote: i64, received: i64) {
        let trip = (received - sent).max(0);
        self.samples.push_back((trip, remote - (sent + trip / 2), received));
        while self.samples.front().map(|s| received - s.2 > KEEP_US).unwrap_or(false) || self.samples.len() > 120 {
            self.samples.pop_front();
        }
    }

    /// Horloge de l'autre PC moins horloge locale.
    pub fn get(&self) -> Option<i64> {
        self.samples.iter().min_by_key(|s| s.0).map(|s| s.1)
    }

    /// Aller-retour le plus court mesuré récemment.
    pub fn trip(&self) -> Option<i64> {
        self.samples.iter().map(|s| s.0).min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_offset_despite_slow_replies() {
        let mut o = Offset::default();
        // L'autre horloge avance de 5 s. Une mesure lente et déséquilibrée ne doit pas compter.
        o.add(1_000, 5_000_000 + 41_000, 42_000);
        o.add(100_000, 5_000_000 + 101_000, 102_000);
        o.add(200_000, 5_000_000 + 205_000, 230_000);
        assert_eq!(o.get(), Some(5_000_000));
        assert_eq!(o.trip(), Some(2_000));
    }

    #[test]
    fn forgets_old_samples() {
        let mut o = Offset::default();
        o.add(0, 1_000, 10);
        o.add(KEEP_US * 2, KEEP_US * 2 + 7_000, KEEP_US * 2 + 1_000);
        assert_eq!(o.get(), Some(6_500));
    }
}
