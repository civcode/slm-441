//! Text and JSON for people and other programs. Documented in `docs/API.md`.

use serde::{Deserialize, Serialize};
use slm_api::protocol::{DateTime, Flags, Range, Response, Sample, Session, Weighting};
use slm_api::{Level, Stats, csv, range_text};
use slm_core::Bucket;

/// One reading.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub time: String,
    pub level_db: f64,
    /// Energy average of the last 60 s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leq_1m_db: Option<f64>,
    pub weighting: String,
    pub response: String,
    pub max_hold: bool,
    /// `null` if the meter reports an unknown range.
    pub range: Option<String>,
    pub low_battery: bool,
}

pub fn tenth(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

impl Reading {
    pub fn new(level: &Level, last_minute: Option<&Stats>) -> Self {
        let f = level.flags;
        Self {
            time: csv::utc(level.time),
            level_db: level.db(),
            leq_1m_db: last_minute.map(|s| tenth(s.leq())),
            weighting: f.weighting.as_str().into(),
            response: f.response.as_str().into(),
            max_hold: f.max_hold,
            range: f.range.limits().map(|_| range_text(f.range)),
            low_battery: f.low_battery,
        }
    }

    pub fn json(&self) -> String {
        serde_json::to_string(self).expect("plain data")
    }

    pub fn text(&self) -> String {
        let mut s = format!("{:.1} dB({})", self.level_db, self.weighting);
        if self.max_hold {
            s += "  MAX hold";
        }
        if self.low_battery {
            s += "  low battery";
        }
        s
    }

    /// With the local time and the average.
    pub fn line(&self) -> String {
        let time = self.time.parse::<jiff::Timestamp>().unwrap_or_else(|_| jiff::Timestamp::now());
        let time = time.to_zoned(jiff::tz::TimeZone::system()).strftime("%H:%M:%S");
        match self.leq_1m_db {
            Some(leq) => format!("{time}  {}  1 min average {leq:.1}", self.text()),
            None => format!("{time}  {}", self.text()),
        }
    }

    pub fn settings(&self) -> String {
        format!(
            "weighting  {}\nresponse   {}\nrange      {}\nmax hold   {}\nbattery    {}\n",
            self.weighting,
            self.response,
            self.range.as_deref().unwrap_or("unknown"),
            if self.max_hold { "on" } else { "off" },
            if self.low_battery { "low" } else { "ok" }
        )
    }
}

#[derive(Serialize)]
pub struct StatsJson {
    start: String,
    weighting: &'static str,
    leq_db: f64,
    min_db: f64,
    max_db: f64,
    readings: u64,
}

impl From<&Bucket> for StatsJson {
    fn from(b: &Bucket) -> Self {
        Self {
            start: csv::utc(b.start),
            weighting: b.weighting.as_str(),
            leq_db: tenth(b.stats.leq()),
            min_db: b.stats.min(),
            max_db: b.stats.max(),
            readings: b.stats.count,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SessionJson {
    start: Option<String>,
    interval_s: u8,
    weighting: String,
    response: String,
    levels_db: Vec<f64>,
}

/// Recordings. Times are from the clock of the meter and have no time zone.
pub fn sessions_json(sessions: &[Session]) -> String {
    let json: Vec<_> = sessions
        .iter()
        .map(|s| SessionJson {
            start: s.start.map(|t| t.to_string()),
            interval_s: s.interval_s,
            weighting: s.flags.weighting.as_str().into(),
            response: s.flags.response.as_str().into(),
            levels_db: s.samples.iter().map(|x| x.db()).collect(),
        })
        .collect();
    serde_json::to_string(&json).expect("plain data") + "\n"
}

/// The reverse of [`sessions_json`].
pub fn parse_sessions(json: &str) -> Result<Vec<Session>, String> {
    let list: Vec<SessionJson> = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(list
        .into_iter()
        .map(|s| Session {
            flags: Flags {
                low_battery: false,
                response: if s.response == "slow" { Response::Slow } else { Response::Fast },
                max_hold: false,
                weighting: if s.weighting == "C" { Weighting::C } else { Weighting::A },
                range: Range::FULL,
            },
            start: s.start.as_deref().and_then(parse_time),
            interval_s: s.interval_s,
            samples: s.levels_db.iter().map(|l| Sample((l * 20.0).round() as u16)).collect(),
        })
        .collect())
}

/// Reads a time such as `2023-05-19T22:35:41`.
pub fn parse_time(text: &str) -> Option<DateTime> {
    let parts: Vec<i32> =
        text.split(['-', 'T', ':']).map(str::parse).collect::<Result<_, _>>().ok()?;
    let [year, rest @ ..] = &parts[..] else { return None };
    let rest: Vec<u8> = rest.iter().map(|v| u8::try_from(*v)).collect::<Result<_, _>>().ok()?;
    let &[month, day, hour, minute, second] = &rest[..] else { return None };
    DateTime::new(*year, month, day, hour, minute, second)
}
