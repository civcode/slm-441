//! The sound level meter as a tool for AI agents.
//!
//! The scope is the instrument: measure, configure, download, and calculate
//! with decibels. History and the purpose of a measurement are left to others.

mod files;
mod worker;

use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::Duration;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::schema_for_output;
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::model::{
    CallToolResult, ContentBlock, ListResourcesResult, PaginatedRequestParams,
    ProgressNotificationParam, ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult,
    Resource, ResourceContents, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slm_api::Settings;
use slm_api::analysis;
use slm_api::protocol::{Response, Session, Weighting};
use slm_device::SettingsChange;
use tokio::sync::oneshot;

use crate::output::{self, Reading};
use crate::{Cli, Source};
use files::{Folder, Statistics, link, local_time};
use worker::{Ended, Job, RunningNames, Worker};

/// Longest measurement in one call.
const MAX_SECONDS: u32 = 300;
/// Longest list an agent can pass. Files are passed by link.
const MAX_VALUES: usize = 1000;
/// Limit for measurements in the background, in case nobody stops them.
const MAX_MINUTES: u32 = 24 * 60;
/// Clients stop waiting when they hear nothing for a while.
const PROGRESS: Duration = Duration::from_secs(5);
/// A file that changed this recently may still be written by another session.
const RECENT_SECONDS: f64 = 10.0;
const FILES_PER_PAGE: usize = 200;

type Answer<T> = Result<Json<T>, String>;
type Context = RequestContext<RoleServer>;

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

#[derive(Clone)]
struct Server {
    jobs: Sender<Job>,
    running: RunningNames,
    folder: Folder,
    allow_control: bool,
    tool_router: ToolRouter<Self>,
}

impl Server {
    fn new(cli: Cli, allow_control: bool, recordings: PathBuf) -> Self {
        let (jobs, running) = worker::start(cli);
        let mut tool_router = Self::tool_router();
        if !allow_control {
            tool_router.remove_route("set_settings");
        }
        // links to files must also work after a change of the working directory
        let recordings = std::path::absolute(&recordings).unwrap_or(recordings);
        Self { jobs, running, folder: Folder(recordings), allow_control, tool_router }
    }

    /// Runs `job` in the thread of the meter. Whoever has the sender answers.
    async fn ask<T: Send + 'static>(
        &self,
        context: &Context,
        job: impl FnOnce(&mut Worker, oneshot::Sender<Result<T, String>>) + Send + 'static,
    ) -> Result<T, String> {
        let (reply, mut result) = oneshot::channel();
        let job: Job = Box::new(move |worker| {
            // otherwise the agent has cancelled the request
            if !reply.is_closed() {
                job(worker, reply);
            }
        });
        self.jobs.send(job).map_err(|_| "the connection to the meter has ended")?;
        let token = context.meta.get_progress_token();
        let start = tokio::time::Instant::now();
        let mut progress = tokio::time::interval_at(start + PROGRESS, PROGRESS);
        loop {
            tokio::select! {
                result = &mut result => {
                    return result.map_err(|_| "the connection to the meter has ended")?;
                }
                () = context.ct.cancelled() => return Err("the request was cancelled".into()),
                _ = progress.tick() => {
                    if let Some(token) = &token {
                        let seconds = start.elapsed().as_secs_f64().round();
                        let message = ProgressNotificationParam::new(token.clone(), seconds);
                        // not important enough to fail
                        let _ = context.peer.notify_progress(message).await;
                    }
                }
            }
        }
    }

    async fn meter<T: Send + 'static>(
        &self,
        context: &Context,
        work: impl FnOnce(&mut Worker) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        // sending fails only if the agent has cancelled the request
        self.ask(context, |worker, reply| drop(reply.send(work(worker)))).await
    }

    fn resource(&self, name: &str) -> Resource {
        let mut text = self.folder.path(name).display().to_string();
        if self.running.lock().unwrap().iter().any(|n| n == name) {
            text += " (still running)";
        }
        Resource::new(link(name), name).with_description(text).with_mime_type("text/csv")
    }
}

/// An answer with links to files, for clients that can open them.
fn with_links(answer: &impl Serialize, links: Vec<Resource>) -> CallToolResult {
    let answer = serde_json::to_value(answer).expect("plain data");
    let mut content = vec![ContentBlock::text(answer.to_string())];
    content.extend(links.into_iter().map(ContentBlock::resource_link));
    let mut result = CallToolResult::success(content);
    result.structured_content = Some(answer);
    result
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
    /// Time of the reading from the clock of this computer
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
struct StartInput {
    /// The measurement ends by itself after this time, 1 to 1440 minutes.
    /// Default: 1440 (24 hours)
    #[schemars(range(min = 1, max = 1440))]
    max_minutes: Option<u32>,
}

#[derive(Serialize, JsonSchema)]
struct StartAnswer {
    /// For stop_measurement and analyze_levels
    link: String,
    /// The file on the computer of the meter. It is written during the measurement.
    path: String,
    /// All times are from the clock of this computer
    started: String,
    /// When the measurement ends by itself
    ends_at_latest: String,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct StopInput {
    /// The link returned by start_measurement
    link: String,
    /// Also report for how long the level was at or above this value in dB
    above_db: Option<f64>,
}

#[derive(Serialize, JsonSchema)]
struct StopAnswer {
    link: String,
    path: String,
    /// All times are from the clock of this computer
    started: String,
    ended: String,
    seconds: f64,
    /// "request", "time limit", "earlier" (before this session, reason unknown), or
    /// an error
    ended_by: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    statistics: Option<Statistics>,
    /// Why there are no statistics
    #[serde(skip_serializing_if = "Option::is_none")]
    problem: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct AnalyzeInput {
    /// Link to a measurement or a downloaded recording. Give either this or
    /// levels_db.
    link: Option<String>,
    /// Up to 1000 levels in dB, measured at a fixed interval and with the same
    /// weighting
    levels_db: Option<Vec<f64>>,
    /// Seconds between the values of levels_db
    interval_s: Option<f64>,
    /// Weighting of levels_db, or which readings of a link to use if both occur
    weighting: Option<WeightingName>,
    /// Also report for how long the level was at or above this value in dB
    above_db: Option<f64>,
}

#[derive(Serialize, JsonSchema)]
struct RecordingAnswer {
    /// For analyze_levels
    link: String,
    /// The file on the computer of the meter
    path: String,
    /// False if the file was there already
    new: bool,
    /// According to the clock of the meter, which may be wrong
    start: Option<String>,
    /// Always "meter"
    clock: String,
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
    /// Time of the download from the clock of this computer
    downloaded: String,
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
    async fn get_level(&self, context: Context) -> Answer<LevelAnswer> {
        let r = self.meter(&context, Worker::read).await?;
        Ok(Json(LevelAnswer {
            level_db: r.level_db,
            time: r
                .time
                .parse::<jiff::Timestamp>()
                .map_or(r.time, |t| local_time(t.as_millisecond() as f64 / 1000.0)),
            weighting: r.weighting,
            response: r.response,
            max_hold: r.max_hold,
        }))
    }

    #[tool(
        description = "Measure the sound level for some seconds and return average (Leq), minimum, \
                       maximum and percentiles. The call takes as long as the measurement. To \
                       measure while something else happens, use start_measurement. The meter hears \
                       everything in the room, not a single source.",
        annotations(title = "Measure sound", read_only_hint = true, open_world_hint = false)
    )]
    async fn measure(
        &self,
        context: Context,
        Parameters(input): Parameters<MeasureInput>,
    ) -> Answer<Statistics> {
        if !(1..=MAX_SECONDS).contains(&input.seconds) {
            return Err(format!("seconds must be from 1 to {MAX_SECONDS}"));
        }
        let time = Duration::from_secs(input.seconds.into());
        let m = self.ask(&context, move |worker, reply| worker.measure(time, reply)).await?;
        let result =
            Statistics::of_rows(&m.rows, Some((m.started, m.ended)), None, input.above_db)?;
        if let Some(missing) = result.missing_seconds {
            return Err(format!(
                "there are no readings for {missing} seconds of the measurement. The meter may have \
                 been switched off, unplugged or busy with a download"
            ));
        }
        Ok(Json(result))
    }

    #[tool(
        description = "Start measuring in the background and return at once, for example to measure \
                       while a program runs. Stop it with stop_measurement. Up to 10 measurements \
                       can overlap, such as one for the whole run and one for each part. The \
                       readings are saved in a CSV file.",
        output_schema = schema_for_output::<StartAnswer>(),
        annotations(
            title = "Start measurement",
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn start_measurement(
        &self,
        context: Context,
        Parameters(input): Parameters<StartInput>,
    ) -> Result<CallToolResult, String> {
        let minutes = input.max_minutes.unwrap_or(MAX_MINUTES);
        if !(1..=MAX_MINUTES).contains(&minutes) {
            return Err(format!("max_minutes must be from 1 to {MAX_MINUTES}"));
        }
        let limit = Duration::from_secs(u64::from(minutes) * 60);
        let folder = self.folder.clone();
        let (name, started) =
            self.meter(&context, move |worker| worker.start(&folder, limit)).await?;
        let answer = StartAnswer {
            link: link(&name),
            path: self.folder.path(&name).display().to_string(),
            started: local_time(started),
            ends_at_latest: local_time(started + limit.as_secs_f64()),
        };
        Ok(with_links(&answer, vec![self.resource(&name)]))
    }

    #[tool(
        description = "Stop a measurement and return its statistics and the file with all readings. \
                       If it has already ended, for example at its time limit, the result covers \
                       the time until then: check ended_by.",
        output_schema = schema_for_output::<StopAnswer>(),
        annotations(
            title = "Stop measurement",
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn stop_measurement(
        &self,
        context: Context,
        Parameters(input): Parameters<StopInput>,
    ) -> Result<CallToolResult, String> {
        let name = self.folder.find(&input.link)?.name;
        if !name.starts_with("measurement-") {
            return Err("this is not a measurement, use analyze_levels".into());
        }
        let wanted = name.clone();
        let known = self.meter(&context, move |worker| Ok(worker.stop(&wanted))).await?;
        let rows = self.folder.rows(&name)?;
        let ended = match known {
            Some(ended) => ended,
            None => ended_earlier(&rows)?,
        };
        let span = Some((ended.started, ended.ended));
        let (statistics, problem) = match Statistics::of_rows(&rows, span, None, input.above_db) {
            Ok(statistics) => (Some(statistics), None),
            Err(problem) => (None, Some(problem)),
        };
        let answer = StopAnswer {
            link: link(&name),
            path: self.folder.path(&name).display().to_string(),
            started: local_time(ended.started),
            ended: local_time(ended.ended),
            seconds: output::tenth(ended.ended - ended.started),
            ended_by: ended.by,
            statistics,
            problem,
        };
        Ok(with_links(&answer, vec![self.resource(&name)]))
    }

    #[tool(
        description = "Show the settings of the meter: weighting (A or C), response (fast or \
                       slow), range, MAX hold and battery.",
        annotations(title = "Show meter settings", read_only_hint = true, open_world_hint = false)
    )]
    async fn get_settings(&self, context: Context) -> Answer<SettingsAnswer> {
        let r = self.meter(&context, Worker::read).await?;
        Ok(Json(settings_answer(r, self.allow_control)))
    }

    #[tool(
        description = "Change the weighting or the response of the meter and return the settings. \
                       The change also affects everything else that uses the meter, such as a \
                       logger, and stays until it is changed again. Not possible while a \
                       measurement is running.",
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
        context: Context,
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
        let work = move |worker: &mut Worker| {
            worker.check_idle()?;
            worker.with(|source| configure(source, settings))
        };
        let r = self.meter(&context, work).await?;
        Ok(Json(settings_answer(r, self.allow_control)))
    }

    #[tool(
        description = "Download all recordings stored in the memory of the meter and save each one \
                       as a CSV file. Returns the files with a summary, not the values. The \
                       recordings stay on the meter, existing files are never changed. A full \
                       memory takes about 3 minutes.",
        output_schema = schema_for_output::<RecordingsAnswer>(),
        annotations(
            title = "Download recordings",
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn download_recordings(&self, context: Context) -> Result<CallToolResult, String> {
        let sessions = self.meter(&context, |worker| worker.with(download)).await?;
        let downloaded = local_time(slm_core::now());
        let mut links = Vec::new();
        let mut recordings = Vec::new();
        for s in &sessions {
            let (name, new) = self.folder.save(s)?;
            links.push(self.resource(&name));
            recordings.push(self.summary(s, &name, new));
        }
        let note = recordings.is_empty().then(|| {
            "The meter reports no recordings. While one is still running, the memory looks empty: \
             stop it on the meter first."
                .to_owned()
        });
        Ok(with_links(&RecordingsAnswer { recordings, downloaded, note }, links))
    }

    #[tool(
        description = "Statistics of one sound over time: average (Leq), minimum, maximum and \
                       percentiles, from a measurement, a downloaded recording or a list of \
                       levels at a fixed interval. Do not average decibels yourself: they are logarithmic.",
        annotations(title = "Analyze levels", read_only_hint = true, open_world_hint = false)
    )]
    fn analyze_levels(&self, Parameters(input): Parameters<AnalyzeInput>) -> Answer<Statistics> {
        let weighting = input.weighting.map(|w| format!("{w:?}"));
        match (input.link, input.levels_db) {
            (Some(link), None) => {
                let rows = self.folder.rows(&self.folder.find(&link)?.name)?;
                Statistics::of_rows(&rows, None, weighting.as_deref(), input.above_db).map(Json)
            }
            (None, Some(levels)) if levels.len() > MAX_VALUES => Err(format!(
                "{} values are too many, at most {MAX_VALUES} are possible",
                levels.len()
            )),
            (None, Some(levels)) => {
                if input.interval_s.is_some_and(|i| !(i > 0.0 && i.is_finite())) {
                    return Err("interval_s must be greater than 0".into());
                }
                Statistics::of_levels(&levels, input.interval_s, weighting, input.above_db)
                    .map(Json)
            }
            _ => Err("give either link or levels_db".into()),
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

impl Server {
    fn summary(&self, s: &Session, name: &str, new: bool) -> RecordingAnswer {
        let levels: Vec<f64> = s.samples.iter().map(|x| x.db()).collect();
        let a = analysis::Analysis::of(&levels).ok();
        RecordingAnswer {
            link: link(name),
            path: self.folder.path(name).display().to_string(),
            new,
            start: s.start.map(|t| t.to_string()),
            clock: "meter".into(),
            interval_s: s.interval_s,
            readings: levels.len(),
            weighting: s.flags.weighting.as_str().into(),
            response: s.flags.response.as_str().into(),
            leq_db: a.as_ref().map(|a| output::tenth(a.leq)),
            min_db: a.as_ref().map(|a| output::tenth(a.min)),
            max_db: a.as_ref().map(|a| output::tenth(a.max)),
        }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        let capabilities = ServerCapabilities::builder().enable_tools().enable_resources().build();
        ServerConfig::new(capabilities)
            .with_server_info(rmcp::model::Implementation::new("slm", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "A sound level meter. It measures the sound at its own position and knows nothing \
                 about the source. Levels are in dB; never mix or compare values with weighting A \
                 and C. Measurements and downloaded recordings are resources; their description \
                 is the path of the file. For past values, use the logging system of the user, if \
                 there is one.",
            )
    }

    async fn list_resources(
        &self,
        request: Option<PaginatedRequestParams>,
        _: Context,
    ) -> Result<ListResourcesResult, ErrorData> {
        let after = request.and_then(|r| r.cursor).unwrap_or_default();
        let mut files = self.folder.list();
        files.retain(|f| f.name > after);
        let more = files.len() > FILES_PER_PAGE;
        files.truncate(FILES_PER_PAGE);
        let next_cursor = files.last().filter(|_| more).map(|f| f.name.clone());
        let resource = |f: &files::Entry| self.resource(&f.name).with_size(f.bytes);
        let mut result = ListResourcesResult::with_all_items(files.iter().map(resource).collect());
        result.next_cursor = next_cursor;
        Ok(result)
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _: Context,
    ) -> Result<ReadResourceResponse, ErrorData> {
        let file = self.folder.find(&request.uri);
        let file = file.map_err(|e| ErrorData::resource_not_found(e, None))?;
        let text = std::fs::read_to_string(&file.path)
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        let contents = ResourceContents::text(text, request.uri).with_mime_type("text/csv");
        Ok(ReadResourceResult::new(vec![contents]).into())
    }
}

// ---------- work

/// For measurements from an earlier session, only the file is left.
fn ended_earlier(rows: &[files::Row]) -> Result<Ended, String> {
    let times = || rows.iter().filter_map(|r| r.time);
    let (Some(started), Some(ended)) = (times().next(), times().next_back()) else {
        return Err("the file has no readings, or its measurement has only just started".into());
    };
    if slm_core::now() - ended < RECENT_SECONDS {
        return Err("another session is still measuring this, or ended a few seconds ago. Only \
                    the session that started a measurement can stop it"
            .into());
    }
    Ok(Ended { started, ended, by: "earlier".into() })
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

fn read(source: &mut Source) -> Result<Reading, String> {
    source.read().map_err(|e| e.to_string())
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

#[cfg(test)]
mod tests {
    use super::*;
    use slm_api::protocol::{DateTime, Flags, Sample};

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
