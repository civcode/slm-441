//! Mathematics with decibels.
//!
//! Two different things: [`Analysis`] describes one sound over time,
//! [`sum`] and [`subtract_background`] combine sounds at the same moment.

/// Statistics of levels at a fixed interval.
#[derive(Debug, Clone, PartialEq)]
pub struct Analysis {
    pub leq: f64,
    pub min: f64,
    pub max: f64,
    /// Exceeded during 10 % of the time: the louder moments.
    pub l10: f64,
    pub l50: f64,
    /// Exceeded during 90 % of the time: the background.
    pub l90: f64,
    pub readings: usize,
}

fn energy(db: f64) -> f64 {
    10f64.powf(db / 10.0)
}

fn check(levels: &[f64]) -> Result<(), String> {
    match levels.iter().find(|l| !(-20.0..=200.0).contains(*l)) {
        Some(l) => Err(format!("{l} is not a plausible sound level in dB")),
        None => Ok(()),
    }
}

impl Analysis {
    pub fn of(levels: &[f64]) -> Result<Self, String> {
        check(levels)?;
        if levels.is_empty() {
            return Err("there are no levels to analyze".into());
        }
        let mut sorted = levels.to_vec();
        sorted.sort_by(f64::total_cmp);
        // linear between the two nearest values
        let quantile = |q: f64| {
            let position = q * (sorted.len() - 1) as f64;
            let (low, high) = (sorted[position.floor() as usize], sorted[position.ceil() as usize]);
            low + (high - low) * position.fract()
        };
        let mean = levels.iter().map(|l| energy(*l)).sum::<f64>() / levels.len() as f64;
        Ok(Self {
            leq: 10.0 * mean.log10(),
            min: sorted[0],
            max: sorted[sorted.len() - 1],
            l10: quantile(0.9),
            l50: quantile(0.5),
            l90: quantile(0.1),
            readings: levels.len(),
        })
    }
}

/// The level of several independent sources together.
pub fn sum(levels: &[f64]) -> Result<f64, String> {
    check(levels)?;
    if levels.len() < 2 {
        return Err("adding needs at least two levels".into());
    }
    Ok(10.0 * levels.iter().map(|l| energy(*l)).sum::<f64>().log10())
}

/// Below this difference, the result of [`subtract_background`] is unreliable.
pub const RELIABLE_DIFFERENCE_DB: f64 = 3.0;

/// The level of a source alone, from the level with and without it.
pub fn subtract_background(total: f64, background: f64) -> Result<f64, String> {
    check(&[total, background])?;
    if total <= background {
        return Err("the total level must be higher than the background".into());
    }
    Ok(10.0 * (energy(total) - energy(background)).log10())
}

/// Sound pressure, relative to 20 micropascals.
pub fn to_pascals(level: f64) -> Result<f64, String> {
    check(&[level])?;
    Ok(20e-6 * 10f64.powf(level / 20.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.05
    }

    #[test]
    fn statistics_over_time() {
        let levels: Vec<f64> = (0..=100).map(|i| 30.0 + f64::from(i) / 10.0).collect();
        let a = Analysis::of(&levels).unwrap();
        assert!(near(a.l10, 39.0) && near(a.l50, 35.0) && near(a.l90, 31.0));
        assert_eq!((a.min, a.max, a.readings), (30.0, 40.0, 101));
        let a = Analysis::of(&[60.0, 80.0]).unwrap();
        assert!(near(a.leq, 77.03));
        assert_eq!(Analysis::of(&[50.0]).unwrap().l90, 50.0);
        assert!(Analysis::of(&[]).is_err());
        assert!(Analysis::of(&[f64::NAN]).is_err());
        assert!(Analysis::of(&[4500.0]).is_err());
    }

    #[test]
    fn sources_at_the_same_moment() {
        assert!(near(sum(&[60.0, 60.0]).unwrap(), 63.0));
        assert!(near(sum(&[45.0, 48.0]).unwrap(), 49.8));
        assert!(sum(&[60.0]).is_err());
        assert!(near(subtract_background(48.0, 40.0).unwrap(), 47.3));
        assert!(subtract_background(40.0, 40.0).is_err());
        assert!((to_pascals(94.0).unwrap() - 1.0).abs() < 0.01);
    }
}
