//! Measurements and recordings as CSV files in one folder.
//!
//! Agents name a file by its link, such as
//! `slm://recordings/measurement-2026-12-23T19-40-00`.

use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::PathBuf;

use schemars::JsonSchema;
use serde::Serialize;
use slm_api::analysis::Analysis;
use slm_api::csv;
use slm_api::protocol::Session;

use crate::output::{self, Reading};

const LINK: &str = "slm://recordings/";
const HEADER: &str = "time,level_db,weighting,response,max_hold";
/// The meter only knows one setting per recording, and no MAX hold.
const HEADER_METER: &str = "time,level_db,weighting,response";
/// Missing readings for longer than this are reported.
const MAX_GAP_SECONDS: f64 = 3.0;

/// One reading.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// Seconds. Only differences have a meaning, because recordings of the meter
    /// have no time zone.
    pub time: Option<f64>,
    pub level: f64,
    pub weighting: String,
    pub response: String,
    pub max_hold: bool,
}

impl Row {
    pub fn new(r: &Reading) -> Self {
        Self {
            time: parse_time(&r.time),
            level: r.level_db,
            weighting: r.weighting.clone(),
            response: r.response.clone(),
            max_hold: r.max_hold,
        }
    }

    pub fn line(&self) -> String {
        let time = self.time.map(local_time).unwrap_or_default();
        let Self { level, weighting, response, max_hold, .. } = self;
        format!("{time},{level:.1},{weighting},{response},{max_hold}\n")
    }

    fn parse(line: &str) -> Option<Self> {
        let mut fields = line.split(',');
        Some(Self {
            time: parse_time(fields.next()?),
            level: fields.next()?.parse().ok()?,
            weighting: fields.next()?.to_owned(),
            response: fields.next()?.to_owned(),
            max_hold: fields.next() == Some("true"),
        })
    }
}

fn parse_time(text: &str) -> Option<f64> {
    match text.parse::<jiff::Timestamp>() {
        Ok(t) => Some(t.as_millisecond() as f64 / 1000.0),
        Err(_) => output::parse_time(text).map(|t| t.to_seconds() as f64),
    }
}

/// With the offset from UTC, so that nobody has to guess the time zone.
pub fn local_time(seconds: f64) -> String {
    format_local(seconds, "%Y-%m-%dT%H:%M:%S%.3f%:z")
}

fn format_local(seconds: f64, format: &str) -> String {
    let time = jiff::Timestamp::from_millisecond((seconds * 1000.0).round() as i64);
    let zone = jiff::tz::TimeZone::system();
    time.map(|t| t.to_zoned(zone).strftime(format).to_string()).unwrap_or_default()
}

// ---------- statistics

#[derive(Debug, PartialEq, Serialize, JsonSchema)]
pub struct Above {
    level_db: f64,
    seconds: f64,
}

#[derive(Debug, PartialEq, Serialize, JsonSchema)]
pub struct Statistics {
    /// Energy average, the usual single value for a varying sound
    pub leq_db: f64,
    pub min_db: f64,
    pub max_db: f64,
    /// Exceeded during 10 % of the time: the louder moments
    pub l10_db: f64,
    /// Exceeded during 50 % of the time
    pub l50_db: f64,
    /// Exceeded during 90 % of the time: the background
    pub l90_db: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds_above: Option<Above>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weighting: Option<String>,
    /// Number of readings. Percentiles from only a few are rough.
    pub readings: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval_s: Option<f64>,
    /// Time without readings, for example because the meter was unplugged
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_seconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

impl Statistics {
    pub fn of_levels(
        levels: &[f64],
        interval: Option<f64>,
        weighting: Option<String>,
        above: Option<f64>,
    ) -> Result<Self, String> {
        let a = Analysis::of(levels)?;
        let seconds_above = match (above, interval) {
            (None, _) => None,
            (Some(_), None) => {
                return Err("above_db needs the interval between the readings".into());
            }
            (Some(level_db), Some(interval)) => {
                let count = levels.iter().filter(|l| **l >= level_db).count();
                Some(Above { level_db, seconds: output::tenth(count as f64 * interval) })
            }
        };
        Ok(Self {
            leq_db: output::tenth(a.leq),
            min_db: output::tenth(a.min),
            max_db: output::tenth(a.max),
            l10_db: output::tenth(a.l10),
            l50_db: output::tenth(a.l50),
            l90_db: output::tenth(a.l90),
            seconds_above,
            weighting,
            readings: a.readings,
            interval_s: interval,
            missing_seconds: None,
            warning: None,
        })
    }

    /// `span` is the start and the end of the measurement, if known. If the
    /// weighting was changed, `weighting` chooses the readings.
    pub fn of_rows(
        rows: &[Row],
        span: Option<(f64, f64)>,
        weighting: Option<&str>,
        above: Option<f64>,
    ) -> Result<Self, String> {
        let (interval, missing) = gaps(rows, span);
        let held = rows.iter().filter(|r| r.max_hold).count();
        let rows: Vec<&Row> = rows.iter().filter(|r| !r.max_hold).collect();
        let Some(first) = rows.first() else {
            return Err(if held > 0 { MAX_HOLD } else { "there are no readings" }.into());
        };
        let chosen = weighting.unwrap_or(&first.weighting);
        let used: Vec<&Row> = rows.iter().copied().filter(|r| r.weighting == chosen).collect();
        if used.len() < rows.len() && weighting.is_none() {
            return Err(format!(
                "the weighting was changed: {} readings are in dB({chosen}), {} are not. They \
                 cannot be combined, so choose one with the parameter weighting of analyze_levels",
                used.len(),
                rows.len() - used.len()
            ));
        }
        if used.is_empty() {
            return Err(format!("there are no readings in dB({chosen})"));
        }
        let levels: Vec<f64> = used.iter().map(|r| r.level).collect();
        let mut result = Self::of_levels(&levels, interval, Some(chosen.to_owned()), above)?;
        result.missing_seconds = missing;
        let mut warnings = Vec::new();
        if held > 0 {
            warnings.push(format!("{held} readings were left out because MAX hold was on."));
        }
        if used.iter().any(|r| r.response != used[0].response) {
            warnings.push(
                "The response was changed, so parts with fast count more than parts with slow."
                    .into(),
            );
        }
        result.warning = (!warnings.is_empty()).then(|| warnings.join(" "));
        Ok(result)
    }
}

pub const MAX_HOLD: &str = "MAX hold is on, so the meter does not show current levels. It can be \
                            turned off with `slm config --max-hold off`";

/// The usual interval and the time without readings.
fn gaps(rows: &[Row], span: Option<(f64, f64)>) -> (Option<f64>, Option<f64>) {
    let times: Vec<f64> = rows.iter().filter_map(|r| r.time).collect();
    let mut between: Vec<f64> =
        times.windows(2).map(|w| w[1] - w[0]).filter(|g| *g > 0.0).collect();
    between.sort_by(f64::total_cmp);
    let usual = between.get(between.len() / 2).copied();
    // the service can be set to a longer interval
    let longest = usual.map_or(MAX_GAP_SECONDS, |i| (2.5 * i).max(MAX_GAP_SECONDS));
    if let (Some((from, to)), Some(first), Some(last)) = (span, times.first(), times.last()) {
        between.extend([first - from, to - last]);
    }
    let missing: f64 =
        between.iter().filter(|g| **g > longest).map(|g| g - usual.unwrap_or(1.0)).sum();
    let interval = usual.or(span.map(|(from, to)| to - from)).map(output::tenth);
    (interval.filter(|i| *i > 0.0), (missing > 0.0).then(|| output::tenth(missing)))
}

// ---------- files

/// A file in the folder.
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub bytes: u64,
}

#[derive(Clone)]
pub struct Folder(pub PathBuf);

pub fn link(name: &str) -> String {
    format!("{LINK}{name}")
}

impl Folder {
    pub fn path(&self, name: &str) -> PathBuf {
        self.0.join(format!("{name}.csv"))
    }

    /// All CSV files with names that need no escaping in a link, sorted by name.
    pub fn list(&self) -> Vec<Entry> {
        let files = std::fs::read_dir(&self.0).into_iter().flatten().flatten();
        let mut list: Vec<Entry> = files
            .filter_map(|f| {
                let name = f.file_name().to_str()?.strip_suffix(".csv")?.to_owned();
                let simple = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
                let bytes = f.metadata().ok().filter(std::fs::Metadata::is_file)?.len();
                (!name.is_empty() && name.chars().all(simple)).then(|| Entry {
                    name,
                    path: f.path(),
                    bytes,
                })
            })
            .collect();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        list
    }

    /// Accepts a link or a name. Only finds files in the folder, so there are no
    /// paths that lead out of it.
    pub fn find(&self, link: &str) -> Result<Entry, String> {
        let name = link.strip_prefix(LINK).unwrap_or(link);
        let name = name.strip_suffix(".csv").unwrap_or(name);
        let entry = self.list().into_iter().find(|e| e.name == name);
        entry.ok_or_else(|| format!("there is no recording {link}"))
    }

    pub fn rows(&self, name: &str) -> Result<Vec<Row>, String> {
        let text = std::fs::read_to_string(self.path(name)).map_err(|e| e.to_string())?;
        parse(&text).ok_or_else(|| format!("{name} is not a recording saved by slm"))
    }

    /// Creates the file for a measurement on this computer.
    pub fn create_measurement(&self, started: f64) -> Result<(String, File), String> {
        let base = format!("measurement-{}", format_local(started, "%Y-%m-%dT%H-%M-%S"));
        self.create(&base, &format!("{HEADER}\n"), false).map(|(name, file)| {
            (name, file.expect("a new file, because existing ones are not accepted"))
        })
    }

    /// Saves a recording of the meter, unless the same one is there already.
    /// Returns its name and whether it is new.
    pub fn save(&self, s: &Session) -> Result<(String, bool), String> {
        let start = s.start.map(|t| t.to_string().replace(':', "-"));
        let base = format!("recording-{}", start.as_deref().unwrap_or("unknown-time"));
        self.create(&base, &csv::session(s), true).map(|(name, file)| (name, file.is_some()))
    }

    /// Never changes existing files. With `known`, an equal file is accepted.
    fn create(
        &self,
        base: &str,
        text: &str,
        known: bool,
    ) -> Result<(String, Option<File>), String> {
        std::fs::create_dir_all(&self.0)
            .map_err(|e| format!("cannot create {}: {e}", self.0.display()))?;
        for n in 1..1000 {
            let name = if n == 1 { base.to_owned() } else { format!("{base}-{n}") };
            let path = self.path(&name);
            match File::create_new(&path) {
                Ok(mut file) => {
                    file.write_all(text.as_bytes())
                        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
                    return Ok((name, Some(file)));
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    if known && std::fs::read_to_string(&path).is_ok_and(|old| old == text) {
                        return Ok((name, None));
                    }
                }
                Err(e) => return Err(format!("cannot create {}: {e}", path.display())),
            }
        }
        Err(format!("too many files named {base}"))
    }
}

/// A last line that was only written in part is left out.
fn parse(text: &str) -> Option<Vec<Row>> {
    let (header, rest) = text.split_once('\n')?;
    if ![HEADER, HEADER_METER].contains(&header) {
        return None;
    }
    let complete = rest.rfind('\n').map_or("", |end| &rest[..end]);
    complete.lines().map(Row::parse).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use slm_api::protocol::{DateTime, Flags, Sample};

    fn row(time: f64, level: f64, weighting: &str) -> Row {
        let weighting = weighting.to_owned();
        Row { time: Some(time), level, weighting, response: "slow".into(), max_hold: false }
    }

    fn rows(count: u32) -> Vec<Row> {
        (0..count).map(|i| row(1000.5 + f64::from(i), 50.0, "A")).collect()
    }

    #[test]
    fn missing_readings_are_reported() {
        let list = rows(10);
        let of = |rows: &[Row]| Statistics::of_rows(rows, Some((1000.0, 1010.0)), None, None);
        let s = of(&list).unwrap();
        assert_eq!((s.missing_seconds, s.interval_s, s.readings), (None, Some(1.0), 10));
        assert_eq!(of(&list[..5]).unwrap().missing_seconds, Some(4.5));
        assert_eq!(of(&list[5..]).unwrap().missing_seconds, Some(4.5));
        assert!(of(&[]).is_err());
        let rare: Vec<_> = (0..6).map(|i| row(1005.0 + 10.0 * f64::from(i), 50.0, "A")).collect();
        let s = Statistics::of_rows(&rare, Some((1000.0, 1060.0)), None, None).unwrap();
        assert_eq!((s.missing_seconds, s.interval_s), (None, Some(10.0)));
    }

    #[test]
    fn weightings_are_never_combined() {
        let mut list = rows(4);
        list[3] = row(1003.5, 70.0, "C");
        let e = Statistics::of_rows(&list, None, None, None).unwrap_err();
        assert!(e.contains("3 readings are in dB(A), 1 are not"), "{e}");
        let s = Statistics::of_rows(&list, None, Some("C"), None).unwrap();
        assert_eq!((s.leq_db, s.readings), (70.0, 1));
    }

    #[test]
    fn held_maxima_are_left_out() {
        let mut list = rows(4);
        list[3].max_hold = true;
        let s = Statistics::of_rows(&list, None, None, None).unwrap();
        assert_eq!(s.readings, 3);
        assert!(s.warning.unwrap().contains("MAX hold"));
        assert!(Statistics::of_rows(&list[3..], None, None, None).is_err());
    }

    #[test]
    fn files_can_be_read_back_even_if_the_last_line_is_incomplete() {
        let line = row(1_766_515_200.123, 44.8, "A").line();
        let text = format!("{HEADER}\n{line}{}", &line[..20]);
        assert_eq!(parse(&text), Some(vec![row(1_766_515_200.123, 44.8, "A")]));
        assert_eq!(parse(&format!("{HEADER}\n")), Some(vec![]));
        assert_eq!(parse("a,b\n1,2\n"), None);
    }

    #[test]
    fn recordings_are_saved_once() {
        let folder = Folder(std::env::temp_dir().join(format!("slm-files-{}", std::process::id())));
        let mut s = Session {
            flags: Flags::from_byte(0x10),
            start: DateTime::new(2025, 1, 2, 3, 4, 5),
            interval_s: 10,
            samples: vec![Sample(1000), Sample(1200)],
        };
        let name = "recording-2025-01-02T03-04-05";
        assert_eq!(folder.save(&s), Ok((name.into(), true)));
        assert_eq!(folder.save(&s), Ok((name.into(), false)));
        s.samples.push(Sample(1100));
        assert_eq!(folder.save(&s), Ok((format!("{name}-2"), true)));
        let rows = folder.rows(name).unwrap();
        let s = Statistics::of_rows(&rows, None, None, None).unwrap();
        assert_eq!((s.min_db, s.max_db, s.interval_s), (50.0, 60.0, Some(10.0)));
        assert_eq!(s.weighting.as_deref(), Some("C"));

        // two measurements in the same second
        let (a, _) = folder.create_measurement(0.0).unwrap();
        let (b, _) = folder.create_measurement(0.0).unwrap();
        assert_eq!(b, format!("{a}-2"));
        assert!(folder.find(&link(&a)).is_ok() && folder.find(&format!("{a}.csv")).is_ok());
        assert!(folder.find("slm://recordings/../secret").is_err());
        assert!(folder.find("").is_err());
        std::fs::remove_dir_all(folder.0).unwrap();
    }
}
