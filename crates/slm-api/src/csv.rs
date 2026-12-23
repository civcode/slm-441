//! Tables for spreadsheets.

use std::fmt::Write;

use slm_protocol::{DateTime, Session};

use crate::Level;

/// UTC with milliseconds, such as `2026-12-23T13:11:44.088Z`.
pub fn utc(seconds: f64) -> String {
    let ms = (seconds * 1000.0).round() as i64;
    format!("{}.{:03}Z", DateTime::from_seconds(ms.div_euclid(1000)), ms.rem_euclid(1000))
}

/// Live readings, with UTC times from the computer.
pub fn levels<'a>(levels: impl IntoIterator<Item = &'a Level>) -> String {
    let mut out = String::from("time,level_db,weighting,response,max_hold\n");
    for l in levels {
        let (w, r) = (l.flags.weighting.as_str(), l.flags.response.as_str());
        let _ = writeln!(out, "{},{:.1},{w},{r},{}", utc(l.time), l.db(), l.flags.max_hold);
    }
    out
}

/// One recording, with times from the clock of the meter and without a time zone.
pub fn session(s: &Session) -> String {
    let mut out = String::from("time,level_db,weighting,response\n");
    let (w, r) = (s.flags.weighting.as_str(), s.flags.response.as_str());
    for (i, sample) in s.samples.iter().enumerate() {
        let time = s.time_of(i).map(|t| t.to_string()).unwrap_or_default();
        let _ = writeln!(out, "{time},{:.2},{w},{r}", sample.db());
    }
    out
}

/// Recordings, with times from the clock of the meter and without a time zone.
pub fn sessions(sessions: &[Session]) -> String {
    let mut out = String::from("recording,time,level_db,weighting,response\n");
    for (n, s) in sessions.iter().enumerate() {
        let (w, r) = (s.flags.weighting.as_str(), s.flags.response.as_str());
        for (i, sample) in s.samples.iter().enumerate() {
            let time = s.time_of(i).map(|t| t.to_string()).unwrap_or_default();
            let _ = writeln!(out, "{},{time},{:.2},{w},{r}", n + 1, sample.db());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use slm_protocol::Flags;

    #[test]
    fn one_line_per_level() {
        let l = Level { time: 1_766_495_504.088_4, tenths_db: 398, flags: Flags::from_byte(0x40) };
        assert_eq!(
            levels([&l]),
            "time,level_db,weighting,response,max_hold\n\
             2025-12-23T13:11:44.088Z,39.8,A,fast,false\n"
        );
    }
}
