//! Minimal calendar arithmetic, enough for meter timestamps.

use std::fmt;

/// A date and time without a time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DateTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl DateTime {
    /// Returns `None` if the date or time does not exist.
    pub fn new(year: i32, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> Option<Self> {
        let valid = (1..=12).contains(&month)
            && (1..=days_in_month(year, month)).contains(&day)
            && hour < 24
            && minute < 60
            && second < 60;
        valid.then_some(Self { year, month, day, hour, minute, second })
    }

    /// Seconds since 1970-01-01 00:00:00, ignoring time zones.
    pub fn to_seconds(self) -> i64 {
        // days from civil, Howard Hinnant's algorithm
        let (m, d) = (i64::from(self.month), i64::from(self.day));
        let y = i64::from(self.year) - i64::from(m <= 2);
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
        let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
        days * 86_400
            + i64::from(self.hour) * 3600
            + i64::from(self.minute) * 60
            + i64::from(self.second)
    }

    pub fn from_seconds(seconds: i64) -> Self {
        let z = seconds.div_euclid(86_400) + 719_468;
        let t = seconds.rem_euclid(86_400);
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        Self {
            year: (yoe + era * 400 + i64::from(month <= 2)) as i32,
            month: month as u8,
            day: (doy - (153 * mp + 2) / 5 + 1) as u8,
            hour: (t / 3600) as u8,
            minute: (t / 60 % 60) as u8,
            second: (t % 60) as u8,
        }
    }

    pub fn plus_seconds(self, seconds: i64) -> Self {
        Self::from_seconds(self.to_seconds() + seconds)
    }
}

impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { year, month, day, hour, minute, second } = self;
        write!(f, "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}")
    }
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_instants() {
        let t = DateTime::new(2025, 6, 1, 12, 15, 30).unwrap();
        assert_eq!(t.to_seconds(), 1_748_780_130);
        assert_eq!(DateTime::from_seconds(0).to_string(), "1970-01-01T00:00:00");
        let end = DateTime::new(2024, 2, 28, 23, 59, 59).unwrap();
        assert_eq!(end.plus_seconds(1).to_string(), "2024-02-29T00:00:00");
        assert_eq!(end.plus_seconds(86_401).to_string(), "2024-03-01T00:00:00");
    }

    #[test]
    fn round_trip() {
        for s in (0..4_102_444_800).step_by(86_400 * 3 + 12_345) {
            assert_eq!(DateTime::from_seconds(s).to_seconds(), s);
        }
    }

    #[test]
    fn impossible_dates_are_rejected() {
        assert!(DateTime::new(2025, 2, 29, 0, 0, 0).is_none());
        assert!(DateTime::new(2000, 0, 0, 0, 0, 0).is_none());
        assert!(DateTime::new(2025, 1, 1, 24, 0, 0).is_none());
    }
}
