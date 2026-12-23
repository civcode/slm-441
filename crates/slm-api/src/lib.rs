//! Messages between the service and its clients. Also compiles for browsers.
//!
//! [`Request`] and [`Event`] travel as JSON over the WebSocket `/v1/stream`.
//! They belong to this project and can change with every version. Other
//! programs should use the documented HTTP interface, see `docs/API.md`.

pub mod analysis;
pub mod csv;
mod wire;

pub use slm_protocol as protocol;
pub use wire::range_text;

use serde::{Deserialize, Serialize};
use slm_protocol::{Flags, Range, Response, Session, Weighting};

/// Port of the service on the local computer.
pub const DEFAULT_PORT: u16 = 5000;

/// One reading with the time it was taken.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Level {
    /// Seconds since 1970-01-01 UTC.
    #[serde(rename = "t")]
    pub time: f64,
    #[serde(rename = "l")]
    pub tenths_db: i16,
    #[serde(rename = "f", with = "wire::flags")]
    pub flags: Flags,
}

impl Level {
    pub fn db(&self) -> f64 {
        f64::from(self.tenths_db) / 10.0
    }

    /// While MAX hold is on, the meter reports a past maximum, which must not
    /// count as a measurement.
    pub fn is_measurement(&self) -> bool {
        !self.flags.max_hold
    }
}

/// Settings to change. `None` keeps the current value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    #[serde(with = "wire::weighting", skip_serializing_if = "Option::is_none")]
    pub weighting: Option<Weighting>,
    #[serde(with = "wire::response", skip_serializing_if = "Option::is_none")]
    pub response: Option<Response>,
    #[serde(with = "wire::range", skip_serializing_if = "Option::is_none")]
    pub range: Option<Range>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_hold: Option<bool>,
}

/// What a client asks for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Request {
    Configure(Settings),
    /// Download the recordings stored in the meter.
    Import,
}

/// What a client is told.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    /// Earlier readings, sent once at the start.
    History(Vec<Level>),
    Connected {
        name: String,
    },
    /// No meter. `problem` explains it, unless none is plugged in.
    Disconnected {
        problem: Option<String>,
    },
    Level(Level),
    /// Number of bytes received so far. The total is not known.
    ImportProgress(usize),
    Imported(#[serde(with = "wire::sessions")] Vec<Session>),
    Failed(String),
}

/// Energy average, minimum and maximum of levels with the same weighting.
///
/// Decibels are logarithmic, so their plain mean would be too low. Energy can
/// be added, so averages of longer times can be built from shorter ones.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stats {
    pub count: u64,
    /// Sum of 10^(L/10).
    pub energy: f64,
    pub min_tenths: i16,
    pub max_tenths: i16,
}

impl Stats {
    pub fn of(level: &Level) -> Self {
        let l = level.tenths_db;
        Self { count: 1, energy: 10f64.powf(level.db() / 10.0), min_tenths: l, max_tenths: l }
    }

    pub fn add(&mut self, other: &Self) {
        self.count += other.count;
        self.energy += other.energy;
        self.min_tenths = self.min_tenths.min(other.min_tenths);
        self.max_tenths = self.max_tenths.max(other.max_tenths);
    }

    pub fn leq(&self) -> f64 {
        10.0 * (self.energy / self.count as f64).log10()
    }

    pub fn min(&self) -> f64 {
        f64::from(self.min_tenths) / 10.0
    }

    pub fn max(&self) -> f64 {
        f64::from(self.max_tenths) / 10.0
    }

    /// Uses only the newest readings with the same weighting, because dB(A)
    /// and dB(C) cannot be combined.
    pub fn of_newest<'a>(newest_first: impl IntoIterator<Item = &'a Level>) -> Option<Self> {
        let mut result: Option<(Weighting, Self)> = None;
        for level in newest_first {
            match &mut result {
                Some((w, _)) if *w != level.flags.weighting => break,
                _ if !level.is_measurement() => {}
                Some((_, stats)) => stats.add(&Self::of(level)),
                None => result = Some((level.flags.weighting, Self::of(level))),
            }
        }
        result.map(|(_, stats)| stats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slm_protocol::HistoryParser;

    fn level(tenths_db: i16, flags: u8) -> Level {
        Level { time: 1.5, tenths_db, flags: Flags::from_byte(flags) }
    }

    #[test]
    fn messages_survive_the_way_through_json() {
        let mut parser = HistoryParser::new();
        parser.feed(&[0xFD, 0x40, 0x28, 0x53, 0x08, 0x30, 0x11, 0x23]).unwrap();
        parser.feed(&[0x01, 0x45, 0x63, 0x2E, 0x3F, 0xC6, 0x04, 0xFF]).unwrap();
        for event in [
            Event::History(vec![level(514, 0xE4)]),
            Event::Connected { name: "x".into() },
            Event::Disconnected { problem: None },
            Event::Level(level(300, 0x17)),
            Event::ImportProgress(8),
            Event::Imported(parser.into_sessions()),
            Event::Failed("x".into()),
        ] {
            let json = serde_json::to_string(&event).unwrap();
            assert_eq!(serde_json::from_str::<Event>(&json).unwrap(), event, "{json}");
        }
        let settings = Settings {
            weighting: Some(Weighting::C),
            response: Some(Response::Slow),
            range: Range::new(3),
            max_hold: Some(false),
        };
        let json = serde_json::to_string(&settings).unwrap();
        assert_eq!(
            json,
            r#"{"weighting":"C","response":"slow","range":"60-110","max_hold":false}"#
        );
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), settings);
        assert_eq!(serde_json::from_str::<Settings>("{}").unwrap(), Settings::default());
        assert!(serde_json::from_str::<Settings>(r#"{"weighting":"B"}"#).is_err());
        assert!(serde_json::from_str::<Settings>(r#"{"wieghting":"A"}"#).is_err());
    }

    #[test]
    fn energy_average_of_the_current_weighting_without_max_hold() {
        let levels = [level(600, 0x10), level(1100, 0x30), level(800, 0x10), level(1200, 0)];
        let s = Stats::of_newest(&levels).unwrap();
        assert!((s.leq() - 77.03).abs() < 0.01);
        assert_eq!((s.count, s.min(), s.max()), (2, 60.0, 80.0));
        assert_eq!(Stats::of_newest(&[]), None);
    }
}
