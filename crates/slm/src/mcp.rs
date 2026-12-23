//! The sound level meter as a tool for AI agents.
//!
//! The scope is the instrument: measure, configure, download, and calculate
//! with decibels. History and the purpose of a measurement are left to others.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::{ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slm_api::analysis::{self, Analysis};
use slm_api::protocol::{Response, Session, Weighting};
use slm_api::{Settings, csv};
use slm_device::SettingsChange;
use tokio_util::sync::CancellationToken;

use crate::output::{self, Reading};
use crate::{Cli, Source, measure as read_meter};

/// Longest measurement in one call. Many agents give up on a tool earlier.
const MAX_SECONDS: u32 = 300;
/// Longest list an agent can pass. Recordings are passed by name.
const MAX_VALUES: usize = 1000;
/// Missing readings for longer than this make a measurement invalid.
const MAX_GAP_SECONDS: f64 = 3.0;
const MAX_HOLD: &str = "MAX hold is on, so the meter does not show current levels. It can be \
                        turned off with `slm config --max-hold off`";
const MISSING_READINGS: &str = "there are no readings for a part of the measurement. The meter may \
                                have been switched off, unplugged or busy with a download, or the \
                                slm service measures too rarely for such a short time";

type Answer<T> = Result<Json<T>, String>;

/// Runs until the agent closes the connection.
pub fn run(cli: Cli, allow_control: bool, recordings: PathBuf) -> Result<(), String> {
    let server = Server::new(cli, allow_control, recordings);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let running = server.serve(rmcp::transport::stdio()).await.map_err(|e| e.to_string())?;
        running.waiting().await.map(drop).map_err(|e| e.to_string())
    })
}

// ---------- access to the meter

type Job = Box<dyn FnOnce(&mut Access) + Send>;

/// Lives in its own thread, so that requests follow one after the other.
///
/// The meter is opened for each request and then released, so that the agent
/// does not block other programs while it is not measuring.
struct Access {
    cli: Cli,
    /// A new simulated meter would forget its settings.
    simulated: Option<Source>,
}

impl Access {
    fn with<T>(
        &mut self,
        work: impl FnOnce(&mut Source) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut source = match self.simulated.take() {
            Some(source) => source,
            None => Source::open(&self.cli).map_err(|e| e.to_string())?,
        };
        let result = work(&mut source);
        if self.cli.sim {
            self.simulated = Some(source);
        }
        result
    }
}

#[derive(Clone)]
struct Server {
    jobs: Sender<Job>,
    recordings: PathBuf,
    allow_control: bool,
    tool_router: ToolRouter<Self>,
}

impl Server {
    fn new(cli: Cli, allow_control: bool, recordings: PathBuf) -> Self {
        let (jobs, incoming) = channel::<Job>();
        thread::spawn(move || {
            let mut access = Access { cli, simulated: None };
            for job in incoming {
                job(&mut access);
            }
        });
        let mut tool_router = Self::tool_router();
        if !allow_control {
            tool_router.remove_route("set_settings");
        }
        Self { jobs, recordings, allow_control, tool_router }
    }

    async fn meter<T: Send + 'static>(
        &self,
        cancelled: CancellationToken,
        work: impl FnOnce(&mut Source, &CancellationToken) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let (reply, result) = tokio::sync::oneshot::channel();
        let job: Job = Box::new(move |access| {
            if !cancelled.is_cancelled() {
                // fails only if the agent has cancelled the request
                let _ = reply.send(access.with(|source| work(source, &cancelled)));
            }
        });
        self.jobs.send(job).map_err(|_| "the connection to the meter has ended")?;
        result.await.map_err(|_| "the connection to the meter has ended")?
    }
}

// ---------- tools

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
enum WeightingName {
    A,
    C,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum ResponseName {
    Fast,
    Slow,
}

#[derive(Serialize, JsonSchema)]
struct LevelAnswer {
    /// Sound level in dB with the given weighting
    level_db: f64,
    weighting: String,
    response: String,
    /// If true, level_db is the held maximum and not the current level
    max_hold: bool,
    /// Local time of the reading
    time: String,
}

#[derive(Serialize, JsonSchema)]
struct SettingsAnswer {
    weighting: String,
    response: String,
    /// Measuring range in dB
    range_db: Option<String>,
    max_hold: bool,
    low_battery: bool,
    /// Whether this server offers the tool set_settings
    can_be_changed: bool,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MeasureInput {
    /// Length of the measurement in seconds, 1 to 300. The call takes as long.
    #[schemars(range(min = 1, max = 300))]
    seconds: u32,
    /// Also report for how long the level was at or above this value in dB
    above_db: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SettingsInput {
    /// Frequency weighting: A is like human hearing, C includes low frequencies
    weighting: Option<WeightingName>,
    /// Time weighting: fast follows short sounds, slow is steadier
    response: Option<ResponseName>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct AnalyzeInput {
    /// File name of a recording, as returned by download_recordings. Give either
    /// this or levels_db.
    recording: Option<String>,
    /// Up to 1000 levels in dB, measured at a fixed interval and with the same
    /// weighting
    levels_db: Option<Vec<f64>>,
    /// Seconds between the values of levels_db
    interval_s: Option<f64>,
    /// Weighting of levels_db
    weighting: Option<WeightingName>,
    /// Also report for how long the level was at or above this value in dB
    above_db: Option<f64>,
}

#[derive(Debug, PartialEq, Serialize, JsonSchema)]
struct Above {
    level_db: f64,
    seconds: f64,
}

#[derive(Debug, PartialEq, Serialize, JsonSchema)]
struct AnalysisAnswer {
    /// Energy average, the usual single value for a varying sound
    leq_db: f64,
    min_db: f64,
    max_db: f64,
    /// Exceeded during 10 % of the time: the louder moments
    l10_db: f64,
    /// Exceeded during 50 % of the time
    l50_db: f64,
    /// Exceeded during 90 % of the time: the background
    l90_db: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    seconds_above: Option<Above>,
    #[serde(skip_serializing_if = "Option::is_none")]
    weighting: Option<String>,
    /// Number of readings. Percentiles from only a few are rough.
    readings: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    interval_s: Option<f64>,
}

#[derive(Serialize, JsonSchema)]
struct RecordingAnswer {
    /// File name, for analyze_levels
    recording: String,
    /// Full path on the computer of the meter
    path: String,
    /// False if the file was there already
    new: bool,
    /// Start according to the clock of the meter, which may be wrong
    start: Option<String>,
    interval_s: u8,
    readings: usize,
    weighting: String,
    response: String,
    leq_db: Option<f64>,
    min_db: Option<f64>,
    max_db: Option<f64>,
}

#[derive(Serialize, JsonSchema)]
struct RecordingsAnswer {
    recordings: Vec<RecordingAnswer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Operation {
    /// Level of all sources together
    Add,
    /// Level of a source alone. Needs exactly two levels: first with the source,
    /// then the background without it.
    SubtractBackground,
    /// Sound pressure of exactly one level
    ToPascals,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SingleLevel {
    level_db: f64,
    /// Levels with different weightings cannot be combined
    weighting: Option<WeightingName>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CombineInput {
    operation: Operation,
    levels: Vec<SingleLevel>,
}

#[derive(Debug, Serialize, JsonSchema)]
struct CombineAnswer {
    #[serde(skip_serializing_if = "Option::is_none")]
    level_db: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pascals: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    warning: Option<String>,
}

#[tool_router]
impl Server {
    #[tool(
        description = "Read the current sound level once. A single reading varies from moment to \
                       moment; use measure for a representative value.",
        annotations(title = "Read sound level", read_only_hint = true, open_world_hint = false)
    )]
    async fn get_level(&self, cancelled: CancellationToken) -> Answer<LevelAnswer> {
        let r = self.meter(cancelled, |source, _| read(source)).await?;
        Ok(Json(LevelAnswer {
            level_db: r.level_db,
            time: local_time(&r.time),
            weighting: r.weighting,
            response: r.response,
            max_hold: r.max_hold,
        }))
    }

    #[tool(
        description = "Measure the sound level for some seconds and return average (Leq), minimum, \
                       maximum and percentiles. The call takes as long as the measurement; many \
                       clients stop waiting after about 60 seconds. The meter hears everything in \
                       the room, not a single source.",
        annotations(title = "Measure sound", read_only_hint = true, open_world_hint = false)
    )]
    async fn measure(
        &self,
        cancelled: CancellationToken,
        Parameters(input): Parameters<MeasureInput>,
    ) -> Answer<AnalysisAnswer> {
        if !(1..=MAX_SECONDS).contains(&input.seconds) {
            return Err(format!("seconds must be from 1 to {MAX_SECONDS}"));
        }
        let seconds = f64::from(input.seconds);
        let readings = self
            .meter(cancelled, move |source, cancelled| take_readings(source, seconds, cancelled))
            .await?;
        let first = &readings.list[0];
        if readings.list.iter().any(|r| r.max_hold) {
            return Err(MAX_HOLD.into());
        }
        if readings.list.iter().any(|r| r.weighting != first.weighting) {
            return Err("the weighting was changed during the measurement, please repeat it".into());
        }
        let levels: Vec<f64> = readings.list.iter().map(|r| r.level_db).collect();
        let weighting = Some(first.weighting.clone());
        analyze(&levels, Some(readings.interval), weighting, input.above_db).map(Json)
    }

    #[tool(
        description = "Show the settings of the meter: weighting (A or C), response (fast or \
                       slow), range, MAX hold and battery.",
        annotations(title = "Show meter settings", read_only_hint = true, open_world_hint = false)
    )]
    async fn get_settings(&self, cancelled: CancellationToken) -> Answer<SettingsAnswer> {
        let r = self.meter(cancelled, |source, _| read(source)).await?;
        Ok(Json(settings_answer(r, self.allow_control)))
    }

    #[tool(
        description = "Change the weighting or the response of the meter and return the settings. \
                       The change also affects everything else that uses the meter, such as a \
                       logger, and stays until it is changed again.",
        annotations(
            title = "Change meter settings",
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn set_settings(
        &self,
        cancelled: CancellationToken,
        Parameters(input): Parameters<SettingsInput>,
    ) -> Answer<SettingsAnswer> {
        let settings = Settings {
            weighting: input.weighting.map(|w| match w {
                WeightingName::A => Weighting::A,
                WeightingName::C => Weighting::C,
            }),
            response: input.response.map(|r| match r {
                ResponseName::Fast => Response::Fast,
                ResponseName::Slow => Response::Slow,
            }),
            ..Default::default()
        };
        if settings == Settings::default() {
            return Err("give a weighting, a response or both".into());
        }
        let r = self.meter(cancelled, move |source, _| configure(source, settings)).await?;
        Ok(Json(settings_answer(r, self.allow_control)))
    }

    #[tool(
        description = "Download all recordings stored in the memory of the meter and save each one \
                       as a CSV file. Returns the files with a summary, not the values. The \
                       recordings stay on the meter, existing files are never changed. A full \
                       memory takes about 3 minutes.",
        annotations(
            title = "Download recordings",
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn download_recordings(&self, cancelled: CancellationToken) -> Answer<RecordingsAnswer> {
        let folder = self.recordings.clone();
        let sessions = self.meter(cancelled, |source, _| download(source)).await?;
        let recordings =
            sessions.iter().map(|s| save(&folder, s)).collect::<Result<Vec<_>, _>>()?;
        let note = recordings.is_empty().then(|| {
            "The meter reports no recordings. While one is still running, the memory looks empty: \
             stop it on the meter first."
                .to_owned()
        });
        Ok(Json(RecordingsAnswer { recordings, note }))
    }

    #[tool(
        description = "Statistics of one sound over time: average (Leq), minimum, maximum and \
                       percentiles, from a downloaded recording or from a list of levels at a \
                       fixed interval. Do not average decibels yourself: they are logarithmic.",
        annotations(title = "Analyze levels", read_only_hint = true, open_world_hint = false)
    )]
    fn analyze_levels(
        &self,
        Parameters(input): Parameters<AnalyzeInput>,
    ) -> Answer<AnalysisAnswer> {
        let weighting = input.weighting.map(|w| format!("{w:?}"));
        match (input.recording, input.levels_db) {
            (Some(name), None) => {
                let r = Recording::load(&self.recordings, &name)?;
                analyze(&r.levels, r.interval, Some(r.weighting), input.above_db).map(Json)
            }
            (None, Some(levels)) if levels.len() > MAX_VALUES => Err(format!(
                "{} values are too many, at most {MAX_VALUES} are possible",
                levels.len()
            )),
            (None, Some(levels)) => {
                if input.interval_s.is_some_and(|i| !(i > 0.0 && i.is_finite())) {
                    return Err("interval_s must be greater than 0".into());
                }
                analyze(&levels, input.interval_s, weighting, input.above_db).map(Json)
            }
            _ => Err("give either recording or levels_db".into()),
        }
    }

    #[tool(
        description = "Calculate with single levels of different sounds at the same moment: add \
                       sources, subtract the background, or convert to sound pressure in pascals. \
                       Not for averages over time, see analyze_levels.",
        annotations(title = "Combine levels", read_only_hint = true, open_world_hint = false)
    )]
    fn combine_levels(&self, Parameters(input): Parameters<CombineInput>) -> Answer<CombineAnswer> {
        combine(&input).map(Json)
    }
}

#[tool_handler(
    router = self.tool_router,
    name = "slm",
    instructions = "A sound level meter. It measures the sound at its own position and knows \
                    nothing about the source. Levels are in dB; never mix or compare values with \
                    weighting A and C. For past values, use the logging system of the user, if \
                    there is one."
)]
impl ServerHandler for Server {}

// ---------- work

fn read(source: &mut Source) -> Result<Reading, String> {
    source.read().map_err(|e| e.to_string())
}

fn settings_answer(r: Reading, can_be_changed: bool) -> SettingsAnswer {
    SettingsAnswer {
        weighting: r.weighting,
        response: r.response,
        range_db: r.range,
        max_hold: r.max_hold,
        low_battery: r.low_battery,
        can_be_changed,
    }
}

/// With the offset from UTC, so that agents need not guess the time zone.
fn local_time(utc: &str) -> String {
    utc.parse::<jiff::Timestamp>().map_or_else(
        |_| utc.to_owned(),
        |t| t.to_zoned(jiff::tz::TimeZone::system()).strftime("%Y-%m-%dT%H:%M:%S%:z").to_string(),
    )
}

fn configure(source: &mut Source, wanted: Settings) -> Result<Reading, String> {
    match source {
        Source::Service(client) => {
            let body = serde_json::to_string(&wanted).expect("plain data");
            let answer = client.put("/v1/settings", &body)?;
            serde_json::from_str(&answer).map_err(|e| e.to_string())
        }
        Source::Meter { meter, .. } => {
            let Settings { weighting, response, range, max_hold } = wanted;
            meter
                .configure(SettingsChange { weighting, response, range, max_hold })
                .map_err(|e| e.to_string())?;
            read(source)
        }
    }
}

struct Readings {
    /// Never empty.
    list: Vec<Reading>,
    interval: f64,
}

fn take_readings(
    source: &mut Source,
    seconds: f64,
    cancelled: &CancellationToken,
) -> Result<Readings, String> {
    let stop = || Err("the measurement was cancelled".to_owned());
    let start = Instant::now();
    let left = || seconds - start.elapsed().as_secs_f64();
    match source {
        Source::Meter { meter, .. } => {
            let mut list = Vec::new();
            loop {
                let level = read_meter(meter)
                    .map_err(|e| format!("the measurement was interrupted: {e}"))?;
                if level.flags.max_hold {
                    return Err(MAX_HOLD.into());
                }
                list.push(Reading::new(&level, None));
                // how often the meter has a new value
                let interval = if level.flags.response == Response::Fast { 0.5 } else { 1.0 };
                let next = list.len() as f64 * interval;
                if next >= seconds {
                    return Ok(Readings { list, interval });
                }
                while start.elapsed().as_secs_f64() < next {
                    if cancelled.is_cancelled() {
                        return stop();
                    }
                    let wait = next - start.elapsed().as_secs_f64();
                    thread::sleep(Duration::from_secs_f64(wait.clamp(0.0, 0.1)));
                }
            }
        }
        Source::Service(client) => {
            // fails at once if there is no meter
            let level: Reading =
                serde_json::from_str(&client.get("/v1/level")?).map_err(|e| e.to_string())?;
            if level.max_hold {
                return Err(MAX_HOLD.into());
            }
            let from = slm_core::now();
            while left() > 0.0 {
                if cancelled.is_cancelled() {
                    return stop();
                }
                thread::sleep(Duration::from_secs_f64(left().clamp(0.0, 0.1)));
            }
            let to = slm_core::now();
            let path =
                format!("/v1/samples?from={}&to={}&limit=100000", csv::utc(from), csv::utc(to));
            let list: Vec<Reading> =
                serde_json::from_str(&client.get(&path)?).map_err(|e| e.to_string())?;
            let interval = check_gaps(&list, from, to)?;
            Ok(Readings { list, interval })
        }
    }
}

/// Returns the usual interval between the readings, or an error if some are
/// missing.
fn check_gaps(list: &[Reading], from: f64, to: f64) -> Result<f64, String> {
    let time = |r: &Reading| {
        r.time.parse::<jiff::Timestamp>().map_or(from, |t| t.as_millisecond() as f64 / 1000.0)
    };
    let times: Vec<f64> = list.iter().map(time).collect();
    let mut gaps: Vec<f64> = times.windows(2).map(|w| w[1] - w[0]).collect();
    gaps.sort_by(f64::total_cmp);
    let interval = gaps.get(gaps.len() / 2).copied();
    // the service can be set to a longer interval
    let longest = interval.map_or(MAX_GAP_SECONDS, |i| (2.5 * i).max(MAX_GAP_SECONDS));
    let (Some(first), Some(last)) = (times.first(), times.last()) else {
        return Err(MISSING_READINGS.into());
    };
    if gaps.last().is_some_and(|g| *g > longest) || first - from > longest || to - last > longest {
        return Err(MISSING_READINGS.into());
    }
    Ok(output::tenth(interval.unwrap_or(to - from)))
}

fn analyze(
    levels: &[f64],
    interval: Option<f64>,
    weighting: Option<String>,
    above: Option<f64>,
) -> Result<AnalysisAnswer, String> {
    let a = Analysis::of(levels)?;
    let seconds_above = match (above, interval) {
        (None, _) => None,
        (Some(_), None) => return Err("above_db also needs interval_s".into()),
        (Some(level_db), Some(interval)) => {
            let count = levels.iter().filter(|l| **l >= level_db).count();
            Some(Above { level_db, seconds: output::tenth(count as f64 * interval) })
        }
    };
    Ok(AnalysisAnswer {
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
    })
}

fn combine(input: &CombineInput) -> Result<CombineAnswer, String> {
    let mut known = input.levels.iter().filter_map(|l| l.weighting);
    if let Some(first) = known.next()
        && known.any(|w| w != first)
    {
        return Err("levels with weighting A and C cannot be combined".into());
    }
    let levels: Vec<f64> = input.levels.iter().map(|l| l.level_db).collect();
    let mut answer = CombineAnswer { level_db: None, pascals: None, warning: None };
    match (&input.operation, &levels[..]) {
        (Operation::Add, _) => {
            answer.level_db = Some(output::tenth(analysis::sum(&levels)?));
            answer.warning =
                Some("Valid for independent sources that sound at the same time".into());
        }
        (Operation::SubtractBackground, &[total, background]) => {
            answer.level_db =
                Some(output::tenth(analysis::subtract_background(total, background)?));
            if total - background < analysis::RELIABLE_DIFFERENCE_DB {
                answer.warning = Some(
                    "Unreliable: the total is less than 3 dB above the background, so small \
                     errors of measurement change the result a lot"
                        .into(),
                );
            }
        }
        (Operation::ToPascals, &[level]) => {
            // three significant digits
            let p = analysis::to_pascals(level)?;
            let scale = 10f64.powf(2.0 - p.log10().floor());
            answer.pascals = Some((p * scale).round() / scale);
        }
        (Operation::SubtractBackground, _) => {
            return Err("subtract_background needs exactly two levels: with the source, then \
                        the background"
                .into());
        }
        (Operation::ToPascals, _) => return Err("to_pascals needs exactly one level".into()),
    }
    Ok(answer)
}

fn download(source: &mut Source) -> Result<Vec<Session>, String> {
    match source {
        Source::Service(client) => output::parse_sessions(&client.post("/v1/import")?),
        Source::Meter { meter, .. } => meter.download(|_| {}).map_err(|e| e.to_string()),
    }
}

/// Saves a recording under a name made from its start time.
fn save(folder: &Path, s: &Session) -> Result<RecordingAnswer, String> {
    std::fs::create_dir_all(folder)
        .map_err(|e| format!("cannot create {}: {e}", folder.display()))?;
    let start = s.start.map(|t| t.to_string());
    let base = start.as_deref().unwrap_or("unknown-time").replace(':', "-");
    let text = csv::session(s);
    for n in 1..1000 {
        let suffix = if n == 1 { String::new() } else { format!("-{n}") };
        let recording = format!("recording-{base}{suffix}.csv");
        let path = folder.join(&recording);
        let new = match std::fs::File::create_new(&path) {
            Ok(mut file) => {
                std::io::Write::write_all(&mut file, text.as_bytes())
                    .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
                true
            }
            // the same recording from an earlier download, or another one
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                match std::fs::read_to_string(&path) {
                    Ok(old) if old == text => false,
                    _ => continue,
                }
            }
            Err(e) => return Err(format!("cannot create {}: {e}", path.display())),
        };
        let levels: Vec<f64> = s.samples.iter().map(|x| x.db()).collect();
        let a = Analysis::of(&levels).ok();
        return Ok(RecordingAnswer {
            recording,
            path: path.display().to_string(),
            new,
            start,
            interval_s: s.interval_s,
            readings: levels.len(),
            weighting: s.flags.weighting.as_str().into(),
            response: s.flags.response.as_str().into(),
            leq_db: a.as_ref().map(|a| output::tenth(a.leq)),
            min_db: a.as_ref().map(|a| output::tenth(a.min)),
            max_db: a.as_ref().map(|a| output::tenth(a.max)),
        });
    }
    Err(format!("too many recordings named {base}"))
}

/// A file written by [`save`].
struct Recording {
    levels: Vec<f64>,
    interval: Option<f64>,
    weighting: String,
}

impl Recording {
    fn load(folder: &Path, name: &str) -> Result<Self, String> {
        // only files in the folder, no paths that lead out of it
        let known = std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .any(|f| f.file_name().to_str() == Some(name) && name.ends_with(".csv"));
        if !known {
            return Err(format!("there is no recording {name}, see download_recordings"));
        }
        let text = std::fs::read_to_string(folder.join(name)).map_err(|e| e.to_string())?;
        Self::parse(&text).ok_or_else(|| format!("{name} is not a recording saved by slm"))
    }

    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != "time,level_db,weighting,response" {
            return None;
        }
        let mut times = Vec::new();
        let mut levels = Vec::new();
        let mut weighting = None;
        for line in lines {
            let mut fields = line.split(',');
            times.push(output::parse_time(fields.next()?));
            levels.push(fields.next()?.parse().ok()?);
            weighting = weighting.or(fields.next());
        }
        let interval = match times[..] {
            [Some(a), Some(b), ..] => Some((b.to_seconds() - a.to_seconds()) as f64),
            _ => None,
        };
        Some(Self {
            levels,
            interval: interval.filter(|i| *i > 0.0),
            weighting: weighting?.to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slm_api::protocol::{DateTime, Flags, Sample};

    fn reading(time: f64) -> Reading {
        let flags = Flags::from_byte(0);
        Reading::new(&slm_api::Level { time, tenths_db: 500, flags }, None)
    }

    #[test]
    fn missing_readings_make_a_measurement_invalid() {
        let list: Vec<_> = (0..10).map(|i| reading(1000.5 + f64::from(i))).collect();
        assert_eq!(check_gaps(&list, 1000.0, 1010.0), Ok(1.0));
        assert!(check_gaps(&list[..5], 1000.0, 1010.0).is_err());
        assert!(check_gaps(&list[5..], 1000.0, 1010.0).is_err());
        assert!(check_gaps(&[], 1000.0, 1001.0).is_err());
        let rare: Vec<_> = (0..6).map(|i| reading(1005.0 + 10.0 * f64::from(i))).collect();
        assert_eq!(check_gaps(&rare, 1000.0, 1060.0), Ok(10.0));
        assert!(check_gaps(&rare[..3], 1000.0, 1060.0).is_err());
    }

    #[test]
    fn combining_levels() {
        let level = |level_db, weighting| SingleLevel { level_db, weighting };
        let run = |operation, levels| combine(&CombineInput { operation, levels });
        let (a, c) = (Some(WeightingName::A), Some(WeightingName::C));
        assert_eq!(
            run(Operation::Add, vec![level(60.0, a), level(60.0, None)]).unwrap().level_db,
            Some(63.0)
        );
        assert!(run(Operation::Add, vec![level(60.0, a), level(60.0, c)]).is_err());
        let r = run(Operation::SubtractBackground, vec![level(48.0, a), level(40.0, a)]).unwrap();
        assert_eq!((r.level_db, r.warning), (Some(47.3), None));
        let r = run(Operation::SubtractBackground, vec![level(41.0, a), level(40.0, a)]).unwrap();
        assert!(r.warning.is_some());
        assert!(run(Operation::SubtractBackground, vec![level(41.0, a)]).is_err());
        let r = run(Operation::ToPascals, vec![level(94.0, None)]).unwrap();
        assert_eq!(r.pascals, Some(1.0));
    }

    #[test]
    fn recordings_are_saved_once_and_can_be_read_back() {
        let folder = std::env::temp_dir().join(format!("slm-mcp-unit-{}", std::process::id()));
        let mut s = Session {
            flags: Flags::from_byte(0x10),
            start: DateTime::new(2025, 1, 2, 3, 4, 5),
            interval_s: 10,
            samples: vec![Sample(1000), Sample(1200)],
        };
        let first = save(&folder, &s).unwrap();
        assert_eq!(
            (first.recording.as_str(), first.new),
            ("recording-2025-01-02T03-04-05.csv", true)
        );
        assert!(!save(&folder, &s).unwrap().new);
        s.samples.push(Sample(1100));
        let other = save(&folder, &s).unwrap();
        assert_eq!(
            (other.recording.as_str(), other.new),
            ("recording-2025-01-02T03-04-05-2.csv", true)
        );
        let r = Recording::load(&folder, &first.recording).unwrap();
        assert_eq!(
            (r.levels, r.interval, r.weighting.as_str()),
            (vec![50.0, 60.0], Some(10.0), "C")
        );
        assert!(Recording::load(&folder, "../secret.csv").is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn sessions_survive_the_http_interface() {
        let s = Session {
            flags: Flags::from_byte(0x10),
            start: DateTime::new(2025, 1, 2, 3, 4, 5),
            interval_s: 10,
            samples: vec![Sample(1000), Sample(1279)],
        };
        let json = output::sessions_json(std::slice::from_ref(&s));
        assert_eq!(output::parse_sessions(&json).unwrap(), [s]);
    }
}
