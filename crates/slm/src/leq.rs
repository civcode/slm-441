use std::collections::VecDeque;
use std::time::{Duration, Instant};

use slm_device::protocol::Weighting;

/// Energy average of the readings within a time window.
///
/// Decibels are logarithmic, so their plain mean would be too low. dB(A) and
/// dB(C) must not be mixed, so a change of weighting starts a new average.
pub struct RollingLeq {
    window: Duration,
    weighting: Option<Weighting>,
    readings: VecDeque<(Instant, f64)>,
}

impl RollingLeq {
    pub fn new(window: Duration) -> Self {
        Self { window, weighting: None, readings: VecDeque::new() }
    }

    /// Adds a reading and returns the current average in dB.
    pub fn add(&mut self, now: Instant, db: f64, weighting: Weighting) -> f64 {
        if self.weighting.replace(weighting) != Some(weighting) {
            self.readings.clear();
        }
        self.readings.push_back((now, 10f64.powf(db / 10.0)));
        while self.readings.front().is_some_and(|(t, _)| now - *t >= self.window) {
            self.readings.pop_front();
        }
        let sum: f64 = self.readings.iter().map(|(_, energy)| energy).sum();
        10.0 * (sum / self.readings.len() as f64).log10()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn averages_energy_within_the_window() {
        let mut leq = RollingLeq::new(Duration::from_secs(60));
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        assert!((leq.add(at(0), 60.0, Weighting::A) - 60.0).abs() < 1e-9);
        // equal parts of 60 and 80 dB give 77.03 dB, not 70
        assert!((leq.add(at(1), 80.0, Weighting::A) - 77.0329).abs() < 1e-3);
        // the first reading has left the window
        assert!((leq.add(at(60), 80.0, Weighting::A) - 80.0).abs() < 1e-9);
        assert!((leq.add(at(61), 50.0, Weighting::C) - 50.0).abs() < 1e-9);
    }
}
