use slm_protocol::Weighting;

use crate::Level;

/// Statistics of the readings on display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stats {
    pub leq: f64,
    pub min: f64,
    pub max: f64,
}

impl Stats {
    /// Uses only the newest readings with the same weighting, because dB(A)
    /// and dB(C) cannot be combined. The mean is taken over the energy.
    pub fn of<'a>(newest_first: impl IntoIterator<Item = &'a Level>) -> Option<Self> {
        let mut weighting: Option<Weighting> = None;
        let (mut energy, mut count) = (0.0, 0u32);
        let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
        for level in newest_first {
            if *weighting.get_or_insert(level.flags.weighting) != level.flags.weighting {
                break;
            }
            let db = level.db();
            energy += 10f64.powf(db / 10.0);
            count += 1;
            min = min.min(db);
            max = max.max(db);
        }
        (count > 0).then(|| Self { leq: 10.0 * (energy / f64::from(count)).log10(), min, max })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slm_protocol::Flags;

    fn level(tenths_db: i16, flags: u8) -> Level {
        Level { time: 0.0, tenths_db, flags: Flags::from_byte(flags) }
    }

    #[test]
    fn energy_mean_of_the_current_weighting() {
        let levels = [level(600, 0x10), level(800, 0x10), level(1200, 0x00)];
        let s = Stats::of(&levels).unwrap();
        assert!((s.leq - 77.03).abs() < 0.01);
        assert_eq!((s.min, s.max), (60.0, 80.0));
        assert_eq!(Stats::of(&[]), None);
    }
}
