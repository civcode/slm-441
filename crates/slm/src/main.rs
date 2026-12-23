mod client;
mod mcp;
mod output;
mod server;

use std::fs::OpenOptions;
use std::io::{self, IsTerminal, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread::sleep;
use std::time::{Duration, Instant};

use clap::{Args, Parser, Subcommand, ValueEnum};
use slm_api::protocol::{Range, Response, Weighting};
use slm_api::{Level, Settings, Stats, csv};
use slm_core::{AnyMeter, Config, Hub, Opener, Store};
use slm_device::{
    Direction, Error, HidTransport, Meter, SettingsChange, SimTransport, TraceTransport, Transport,
    list_devices,
};

use client::Client;
use output::Reading;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Read, log and share sound levels from the SLM-441 USB sound level meter.
///
/// Without a command, `slm` opens the graphical interface.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Use a simulated meter instead of real hardware
    #[arg(long, global = true)]
    sim: bool,
    /// Path of the meter to use, as shown by `slm list` [default: first one found]
    #[arg(long, global = true, value_name = "PATH", conflicts_with = "sim")]
    device: Option<String>,
    /// Show the raw messages on standard error, for troubleshooting
    #[arg(long, global = true)]
    trace: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Open the graphical interface
    #[cfg(feature = "gui")]
    Gui,
    /// Measure and store continuously, with a web interface
    Serve(ServeArgs),
    /// Give AI agents access to the meter (Model Context Protocol)
    Mcp(McpArgs),
    /// List connected meters
    List,
    /// Print the current sound level once
    Read {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Print the sound level continuously
    Watch(WatchArgs),
    /// Show or change the settings of the meter
    Config(ConfigArgs),
    /// Download the recordings stored in the meter
    Dump(DumpArgs),
}

#[derive(Args)]
struct McpArgs {
    /// Allow agents to change the weighting and the response of the meter
    #[arg(long)]
    allow_control: bool,
    /// Folder for downloaded recordings [default: `recordings` in the data folder]
    #[arg(long, value_name = "FOLDER")]
    recordings: Option<PathBuf>,
}

#[derive(Args)]
struct ServeArgs {
    /// Address to listen on. Use 0.0.0.0:5000 for access from other computers
    #[arg(long, value_name = "ADDRESS", default_value_t = Client::address())]
    listen: SocketAddr,
    /// Seconds between readings [default: as often as the meter has new values]
    #[arg(short, long, value_parser = parse_interval)]
    interval: Option<f64>,
    /// Folder for the database [default: the data folder of the user]
    #[arg(long, value_name = "FOLDER")]
    data: Option<PathBuf>,
    #[command(flatten)]
    settings: SettingsArgs,
}

#[derive(Args)]
struct WatchArgs {
    /// Seconds between readings
    #[arg(short, long, default_value_t = 1.0, value_parser = parse_interval)]
    interval: f64,
    /// Print one JSON object per line
    #[arg(long)]
    json: bool,
    /// Stop after this many readings
    #[arg(short = 'n', long)]
    count: Option<u64>,
    /// Wait for the meter if it is not connected yet
    #[arg(long)]
    wait: bool,
}

#[derive(Args)]
struct ConfigArgs {
    #[command(flatten)]
    settings: SettingsArgs,
    /// Hold the maximum. The meter then shows no current levels
    #[arg(long, value_enum)]
    max_hold: Option<OnOff>,
}

#[derive(Args)]
struct SettingsArgs {
    /// Frequency weighting
    #[arg(long, value_enum, ignore_case = true)]
    weighting: Option<WeightingArg>,
    /// Time weighting
    #[arg(long, value_enum)]
    response: Option<ResponseArg>,
    /// Measuring range in dB
    #[arg(long, value_enum)]
    range: Option<RangeArg>,
}

impl SettingsArgs {
    fn settings(&self) -> Settings {
        Settings {
            weighting: self.weighting.map(|w| match w {
                WeightingArg::A => Weighting::A,
                WeightingArg::C => Weighting::C,
            }),
            response: self.response.map(|r| match r {
                ResponseArg::Fast => Response::Fast,
                ResponseArg::Slow => Response::Slow,
            }),
            range: self.range.and_then(|r| Range::new(r as u8)),
            max_hold: None,
        }
    }
}

#[derive(Args)]
struct DumpArgs {
    /// Write to this file instead of standard output
    #[arg(short, long)]
    output: Option<PathBuf>,
    #[arg(long, value_enum, default_value = "csv")]
    format: DumpFormat,
    /// Overwrite an existing file
    #[arg(long)]
    force: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum WeightingArg {
    #[value(name = "A")]
    A,
    #[value(name = "C")]
    C,
}

#[derive(Clone, Copy, ValueEnum)]
enum ResponseArg {
    Fast,
    Slow,
}

#[derive(Clone, Copy, ValueEnum)]
enum RangeArg {
    #[value(name = "30-130")]
    R0,
    #[value(name = "30-80")]
    R1,
    #[value(name = "50-100")]
    R2,
    #[value(name = "60-110")]
    R3,
    #[value(name = "80-130")]
    R4,
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
enum OnOff {
    On,
    Off,
}

#[derive(Clone, Copy, ValueEnum)]
enum DumpFormat {
    Csv,
    Json,
}

fn parse_interval(s: &str) -> std::result::Result<f64, String> {
    match s.parse::<f64>() {
        // the meter itself measures at most 8 times per second
        Ok(v) if (0.125..=86_400.0).contains(&v) => Ok(v),
        _ => Err("must be a number of seconds from 0.125 to 86400".into()),
    }
}

fn main() -> ExitCode {
    match run(&Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        // the reader went away, for example `slm watch | head`
        Err(e) if is_broken_pipe(e.as_ref()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("slm: {e}");
            ExitCode::FAILURE
        }
    }
}

fn is_broken_pipe(e: &(dyn std::error::Error + 'static)) -> bool {
    e.downcast_ref::<io::Error>().is_some_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
}

fn run(cli: &Cli) -> Result {
    let Some(command) = &cli.command else {
        return gui(cli);
    };
    match command {
        #[cfg(feature = "gui")]
        Command::Gui => gui(cli),
        Command::Serve(args) => serve(cli, args),
        Command::Mcp(args) => {
            let folder = args.recordings.clone();
            let folder = folder.unwrap_or_else(|| data_folder(None).join("recordings"));
            // no other text on standard output: it belongs to the protocol
            Ok(mcp::run(cli.meter_options(), args.allow_control, folder)?)
        }
        Command::List => list(cli),
        Command::Read { json } => {
            let reading = Source::open(cli)?.read()?;
            let text = if *json { reading.json() } else { reading.text() };
            Ok(writeln!(io::stdout(), "{text}")?)
        }
        Command::Watch(args) => watch(cli, args),
        Command::Config(args) => config(cli, args),
        Command::Dump(args) => dump(cli, args),
    }
}

impl Cli {
    /// Only the options that select the meter.
    fn meter_options(&self) -> Self {
        Self { sim: self.sim, device: self.device.clone(), trace: self.trace, command: None }
    }
}

// ---------- where the data comes from

/// The service if it is running, since only one program can use the meter.
enum Source {
    Service(Client),
    Meter { meter: AnyMeter, minute: Vec<Level> },
}

impl Source {
    fn open(cli: &Cli) -> std::result::Result<Self, Error> {
        if let Some(client) = service(cli) {
            return Ok(Self::Service(client));
        }
        Ok(Self::Meter { meter: opener(cli)()?, minute: Vec::new() })
    }

    fn read(&mut self) -> Result<Reading> {
        match self {
            Self::Service(client) => Ok(serde_json::from_str(&client.get("/v1/level")?)?),
            Self::Meter { meter, .. } => Ok(Reading::new(&measure(meter)?, None)),
        }
    }

    /// Also has the average of the last minute.
    fn read_next(&mut self) -> Result<Reading> {
        let Self::Meter { meter, minute } = self else { return self.read() };
        let level = measure(meter)?;
        minute.push(level);
        minute.retain(|l| l.time > level.time - 60.0);
        Ok(Reading::new(&level, Stats::of_newest(minute.iter().rev()).as_ref()))
    }
}

fn measure(meter: &mut AnyMeter) -> std::result::Result<Level, Error> {
    let r = meter.measure()?;
    Ok(Level { time: slm_core::now(), tenths_db: r.tenths_db, flags: r.flags })
}

/// Options for a specific meter always use that meter directly.
fn service(cli: &Cli) -> Option<Client> {
    let direct = cli.sim || cli.trace || cli.device.is_some();
    (!direct).then(|| Client::find(read_token(&data_folder(None)))).flatten()
}

fn opener(cli: &Cli) -> Opener {
    let (sim, device, trace) = (cli.sim, cli.device.clone(), cli.trace);
    Box::new(move || {
        let transport: Box<dyn Transport> = if sim {
            Box::new(SimTransport::new((slm_core::now() * 1e6) as u64))
        } else {
            Box::new(HidTransport::open(device.as_deref())?)
        };
        if !trace {
            return Ok(Meter::new(transport));
        }
        let start = Instant::now();
        let traced: Box<dyn Transport> =
            Box::new(TraceTransport::new(transport, move |direction, report| {
                let arrow = if direction == Direction::ToMeter { "->" } else { "<-" };
                let bytes = report.map(|b| format!("{b:02X}")).join(" ");
                eprintln!("{:9.3} {arrow} {bytes}", start.elapsed().as_secs_f64());
            }));
        Ok(Meter::new(traced))
    })
}

// ---------- service

fn data_folder(chosen: Option<&Path>) -> PathBuf {
    let default = || dirs::data_dir().unwrap_or_else(|| ".".into()).join("slm");
    chosen.map_or_else(default, Path::to_owned)
}

fn read_token(folder: &Path) -> Option<String> {
    let text = std::fs::read_to_string(folder.join("token")).ok()?;
    Some(text.trim().to_owned()).filter(|t| !t.is_empty())
}

/// Reads or creates the token for access from other computers.
fn token(folder: &Path) -> Result<String> {
    if let Some(token) = read_token(folder) {
        return Ok(token);
    }
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|e| format!("cannot create a token: {e}"))?;
    let token: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(folder.join("token"))?.write_all(token.as_bytes())?;
    Ok(token)
}

fn start_hub(
    cli: &Cli,
    folder: &Path,
    interval: Option<Duration>,
    settings: Settings,
) -> Result<Hub> {
    let store = if cli.sim {
        Store::in_memory()? // invented values must not end up in the real database
    } else {
        std::fs::create_dir_all(folder)
            .map_err(|e| format!("cannot create {}: {e}", folder.display()))?;
        let file = folder.join("slm.db");
        Store::open(&file).map_err(|e| format!("cannot open {}: {e}", file.display()))?
    };
    let name = if cli.sim { "Simulated meter" } else { "SLM-441" };
    Ok(Hub::start(Config { name: name.into(), open: opener(cli), store, interval, settings }))
}

fn serve(cli: &Cli, args: &ServeArgs) -> Result {
    let folder = data_folder(args.data.as_deref());
    let listener = TcpListener::bind(args.listen)
        .map_err(|e| format!("cannot listen on {}: {e}. Is slm already running?", args.listen))?;
    let interval = args.interval.map(Duration::from_secs_f64);
    let hub = start_hub(cli, &folder, interval, args.settings.settings())?;
    let token = if args.listen.ip().is_loopback() {
        None
    } else {
        std::fs::create_dir_all(&folder)?;
        Some(token(&folder)?)
    };
    let query = token.as_ref().map(|t| format!("?token={t}")).unwrap_or_default();
    let address = server::start(hub, listener, token)?;
    let host =
        if address.ip().is_unspecified() { "COMPUTER".into() } else { address.ip().to_string() };
    let mut text =
        format!("slm is running. Web interface: http://{host}:{}/{query}\n", address.port());
    if !query.is_empty() {
        text += "The connection is not encrypted. Use it only in a network you trust.\n";
    }
    // keeps running if nobody reads the output
    let _ = io::stdout().write_all(text.as_bytes()).and_then(|()| io::stdout().flush());
    loop {
        std::thread::park();
    }
}

#[cfg(feature = "gui")]
fn gui(cli: &Cli) -> Result {
    let unset = |name| std::env::var_os(name).is_none_or(|v| v.is_empty());
    if cfg!(target_os = "linux") && unset("DISPLAY") && unset("WAYLAND_DISPLAY") {
        let text = "there is no display to open a window. Use `slm serve` for the web interface, \
                    or see `slm --help`";
        return Err(text.into());
    }
    let url = match service(cli) {
        Some(client) => client.stream_url(),
        None => {
            // other programs can use this service too while the window is open
            let mut any_port = Client::address();
            any_port.set_port(0);
            let address = if cli.sim { any_port } else { Client::address() };
            let listener = TcpListener::bind(address).or_else(|_| TcpListener::bind(any_port))?;
            let hub = start_hub(cli, &data_folder(None), None, Settings::default())?;
            format!("ws://{}/v1/stream", server::start(hub, listener, None)?)
        }
    };
    slm_ui::run(url).map_err(|e| format!("cannot open a window: {e}").into())
}

#[cfg(not(feature = "gui"))]
fn gui(_: &Cli) -> Result {
    let text = "this version has no window. Use `slm serve` for the web interface, \
                or see `slm --help`";
    Err(text.into())
}

// ---------- commands

fn list(cli: &Cli) -> Result {
    let mut out = io::stdout().lock();
    if cli.sim {
        writeln!(out, "simulated meter")?;
        return Ok(());
    }
    let devices = list_devices()?;
    if devices.is_empty() {
        return Err(Error::NotFound.into());
    }
    for d in devices {
        let names = [d.manufacturer, d.product, d.serial].into_iter().flatten();
        writeln!(out, "{}\t{}", d.path, names.collect::<Vec<_>>().join(" "))?;
    }
    Ok(())
}

fn watch(cli: &Cli, args: &WatchArgs) -> Result {
    let interval = Duration::from_secs_f64(args.interval);
    let mut source = match Source::open(cli) {
        Ok(s) => Some(s),
        Err(e @ Error::NotFound) if args.wait => {
            eprintln!("slm: {e} Waiting ...");
            None
        }
        Err(e) => return Err(e.into()),
    };
    let mut next = Instant::now();
    let mut printed = 0;
    let mut problem = String::new();

    while args.count.is_none_or(|n| printed < n) {
        let result = match &mut source {
            Some(s) => s.read_next(),
            None => Source::open(cli).map_err(Into::into).and_then(|mut s| {
                let first = s.read_next()?;
                source = Some(s);
                Ok(first)
            }),
        };
        match result {
            Ok(reading) => {
                if !problem.is_empty() {
                    eprintln!("slm: connected");
                    problem.clear();
                    next = Instant::now();
                }
                let text = if args.json { reading.json() } else { reading.line() };
                let mut out = io::stdout().lock();
                writeln!(out, "{text}")?;
                out.flush()?;
                printed += 1;
                // keep to the grid without catching up on missed readings
                next = (next + interval).max(Instant::now());
                sleep(next.saturating_duration_since(Instant::now()));
            }
            // a gap is a gap: nothing is written to standard output
            Err(e) => {
                source = None;
                // say why once, not every two seconds
                if e.to_string() != problem {
                    problem = e.to_string();
                    eprintln!("slm: {problem}. Trying again ...");
                }
                sleep(Duration::from_secs(2));
            }
        }
    }
    Ok(())
}

fn config(cli: &Cli, args: &ConfigArgs) -> Result {
    let wanted =
        Settings { max_hold: args.max_hold.map(|v| v == OnOff::On), ..args.settings.settings() };
    let mut source = Source::open(cli)?;
    let mut error = None;
    if wanted != Settings::default() {
        match &mut source {
            Source::Service(client) => {
                let body = serde_json::to_string(&wanted)?;
                client.put("/v1/settings", &body)?;
            }
            Source::Meter { meter, .. } => {
                let Settings { weighting, response, range, max_hold } = wanted;
                match meter.configure(SettingsChange { weighting, response, range, max_hold }) {
                    Ok(_) => {}
                    Err(e @ Error::SettingsNotApplied { .. }) => error = Some(e),
                    Err(e) => return Err(e.into()),
                }
            }
        }
    }
    write!(io::stdout(), "{}", source.read()?.settings())?;
    error.map_or(Ok(()), |e| Err(e.into()))
}

fn dump(cli: &Cli, args: &DumpArgs) -> Result {
    if let Some(path) = args.output.as_deref().filter(|p| p.exists() && !args.force) {
        let name = path.display();
        return Err(format!("{name} already exists, use --force to overwrite it").into());
    }
    let text = match Source::open(cli)? {
        Source::Service(client) => {
            eprintln!("Downloading through the slm service ...");
            client.post(match args.format {
                DumpFormat::Csv => "/v1/import?format=csv",
                DumpFormat::Json => "/v1/import",
            })?
        }
        Source::Meter { mut meter, .. } => {
            let progress = io::stderr().is_terminal();
            let sessions = meter.download(|bytes| {
                if progress && bytes % 800 == 0 {
                    eprint!("\r{} kB received", bytes / 1000);
                }
            });
            if progress {
                eprint!("\r                    \r");
            }
            let sessions = sessions?;
            let samples: usize = sessions.iter().map(|s| s.samples.len()).sum();
            match sessions.len() {
                // seen on a real meter: the memory looks empty until the recording ends
                0 => {
                    eprintln!("no recordings. If one is still running on the meter, stop it first");
                }
                1 => eprintln!("1 recording, {samples} samples"),
                n => eprintln!("{n} recordings, {samples} samples"),
            }
            match args.format {
                DumpFormat::Csv => csv::sessions(&sessions),
                DumpFormat::Json => output::sessions_json(&sessions),
            }
        }
    };
    match &args.output {
        Some(path) => std::fs::write(path, text)
            .map_err(|e| format!("cannot write {}: {e}", path.display()).into()),
        None => Ok(io::stdout().write_all(text.as_bytes())?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_line_is_consistent() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
        for (arg, limits) in [(RangeArg::R0, (30, 130)), (RangeArg::R4, (80, 130))] {
            assert_eq!(Range::new(arg as u8).unwrap().limits(), Some(limits));
        }
    }
}
