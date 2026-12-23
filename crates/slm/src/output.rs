use std::fmt::Write as _;
use std::io::{self, Write};

use serde::Serialize;
use slm_device::protocol::{Flags, Range, Reading, Session};

#[derive(Serialize)]
struct ReadingJson {
    time: String,
    level_db: f64,
    /// Energy average of the last 60 s, only when watching.
    #[serde(skip_serializing_if = "Option::is_none")]
    leq_1m_db: Option<f64>,
    weighting: &'static str,
    response: &'static str,
    max_hold: bool,
    /// `null` if the meter reports an unknown range.
    range: Option<String>,
    low_battery: bool,
}

pub fn reading_json(r: &Reading, leq: Option<f64>) -> String {
    let json = ReadingJson {
        time: format!("{:.3}", jiff::Timestamp::now()),
        level_db: r.db(),
        leq_1m_db: leq.map(|v| (v * 10.0).round() / 10.0),
        weighting: r.flags.weighting.as_str(),
        response: r.flags.response.as_str(),
        max_hold: r.flags.max_hold,
        range: range_text(r.flags.range),
        low_battery: r.flags.low_battery,
    };
    serde_json::to_string(&json).expect("plain data")
}

pub fn reading_text(r: &Reading) -> String {
    let mut s = format!("{:.1} dB({})", r.db(), r.flags.weighting.as_str());
    if r.flags.max_hold {
        s += "  MAX";
    }
    if r.flags.low_battery {
        s += "  low battery";
    }
    s
}

pub fn reading_line(r: &Reading, leq: f64) -> String {
    let time = jiff::Zoned::now().strftime("%H:%M:%S");
    format!("{time}  {}  1 min average {leq:.1}", reading_text(r))
}

pub fn settings_text(f: Flags) -> String {
    let on_off = |v| if v { "on" } else { "off" };
    let mut s = String::new();
    let _ = writeln!(s, "weighting  {}", f.weighting.as_str());
    let _ = writeln!(s, "response   {}", f.response.as_str());
    let _ = writeln!(s, "range      {}", range_text(f.range).unwrap_or_else(|| "unknown".into()));
    let _ = writeln!(s, "max hold   {}", on_off(f.max_hold));
    let _ = writeln!(s, "battery    {}", if f.low_battery { "low" } else { "ok" });
    s
}

fn range_text(r: Range) -> Option<String> {
    r.limits().map(|(lo, hi)| format!("{lo}-{hi}"))
}

/// Times are from the clock of the meter and have no time zone.
pub fn sessions_csv(out: &mut impl Write, sessions: &[Session]) -> io::Result<()> {
    writeln!(out, "recording,time,level_db,weighting,response")?;
    for (n, s) in sessions.iter().enumerate() {
        let (weighting, response) = (s.flags.weighting.as_str(), s.flags.response.as_str());
        for (i, sample) in s.samples.iter().enumerate() {
            let time = s.time_of(i).map(|t| t.to_string()).unwrap_or_default();
            writeln!(out, "{},{time},{:.2},{weighting},{response}", n + 1, sample.db())?;
        }
    }
    Ok(())
}

/// Times are UTC from the clock of the computer.
#[cfg(feature = "gui")]
pub fn levels_csv(out: &mut impl Write, levels: &[slm_ui::Level]) -> io::Result<()> {
    writeln!(out, "time,level_db,weighting,response")?;
    for l in levels {
        let time = jiff::Timestamp::from_millisecond((l.time * 1000.0).round() as i64);
        let time = time.map(|t| format!("{t:.3}")).unwrap_or_default();
        let (weighting, response) = (l.flags.weighting.as_str(), l.flags.response.as_str());
        writeln!(out, "{time},{:.1},{weighting},{response}", l.db())?;
    }
    Ok(())
}

#[derive(Serialize)]
struct SessionJson {
    start: Option<String>,
    interval_s: u8,
    weighting: &'static str,
    response: &'static str,
    levels_db: Vec<f64>,
}

pub fn sessions_json(out: &mut impl Write, sessions: &[Session]) -> io::Result<()> {
    let json: Vec<_> = sessions
        .iter()
        .map(|s| SessionJson {
            start: s.start.map(|t| t.to_string()),
            interval_s: s.interval_s,
            weighting: s.flags.weighting.as_str(),
            response: s.flags.response.as_str(),
            levels_db: s.samples.iter().map(|x| x.db()).collect(),
        })
        .collect();
    serde_json::to_writer(&mut *out, &json)?;
    writeln!(out)
}
