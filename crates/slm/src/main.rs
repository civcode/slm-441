#[cfg(feature = "gui")]
mod gui;
mod leq;
mod output;

use std::fs::OpenOptions;
use std::io::{self, BufWriter, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread::sleep;
use std::time::{Duration, Instant};

use clap::{Args, Parser, Subcommand, ValueEnum};
use slm_device::protocol::{Range, Response, Weighting};
use slm_device::{
    Direction, Error, HidTransport, Meter, SettingsChange, SimTransport, TraceTransport, Transport,
    list_devices,
};

use leq::RollingLeq;

type AnyMeter = Meter<Box<dyn Transport>>;
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Read, log and configure the SLM-441 USB sound level meter.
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
    /// Frequency weighting
    #[arg(long, value_enum, ignore_case = true)]
    weighting: Option<WeightingArg>,
    /// Time weighting
    #[arg(long, value_enum)]
    response: Option<ResponseArg>,
    /// Measuring range in dB (the SLM-441 may ignore this)
    #[arg(long, value_enum)]
    range: Option<RangeArg>,
    /// Hold the maximum (the SLM-441 may ignore this)
    #[arg(long, value_enum)]
    max_hold: Option<OnOff>,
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
        Command::List => list(cli),
        Command::Read { json } => {
            let reading = open(cli)?.measure()?;
            let mut out = io::stdout().lock();
            if *json {
                writeln!(out, "{}", output::reading_json(&reading, None))?;
            } else {
                writeln!(out, "{}", output::reading_text(&reading))?;
            }
            Ok(())
        }
        Command::Watch(args) => watch(cli, args),
        Command::Config(args) => config(cli, args),
        Command::Dump(args) => dump(cli, args),
    }
}

#[cfg(feature = "gui")]
fn gui(cli: &Cli) -> Result {
    let unset = |name| std::env::var_os(name).is_none_or(|v| v.is_empty());
    if cfg!(target_os = "linux") && unset("DISPLAY") && unset("WAYLAND_DISPLAY") {
        return Err(
            "there is no display to open a window. For the commands, see `slm --help`".into()
        );
    }
    let name = if cli.sim { "Simulated meter" } else { "SLM-441" };
    let (sim, device, trace) = (cli.sim, cli.device.clone(), cli.trace);
    let result = gui::run(name.into(), Box::new(move || open_meter(sim, device.as_deref(), trace)));
    result.map_err(|e| {
        format!("cannot open a window: {e}\nUse a command instead, see `slm --help`").into()
    })
}

#[cfg(not(feature = "gui"))]
fn gui(_: &Cli) -> Result {
    Err("this version has no graphical interface, see `slm --help`".into())
}

fn open(cli: &Cli) -> std::result::Result<AnyMeter, Error> {
    open_meter(cli.sim, cli.device.as_deref(), cli.trace)
}

fn open_meter(
    sim: bool,
    device: Option<&str>,
    trace: bool,
) -> std::result::Result<AnyMeter, Error> {
    let transport: Box<dyn Transport> = if sim {
        let seed = jiff::Timestamp::now().as_microsecond() as u64;
        Box::new(SimTransport::new(seed))
    } else {
        Box::new(HidTransport::open(device)?)
    };
    let transport: Box<dyn Transport> = if trace {
        let start = Instant::now();
        Box::new(TraceTransport::new(transport, move |direction, report| {
            let arrow = if direction == Direction::ToMeter { "->" } else { "<-" };
            let bytes = report.map(|b| format!("{b:02X}")).join(" ");
            eprintln!("{:9.3} {arrow} {bytes}", start.elapsed().as_secs_f64());
        }))
    } else {
        transport
    };
    Ok(Meter::new(transport))
}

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
    let mut meter = match open(cli) {
        Ok(m) => Some(m),
        Err(e @ Error::NotFound) if args.wait => {
            eprintln!("slm: {e} Waiting ...");
            None
        }
        Err(e) => return Err(e.into()),
    };
    let mut leq = RollingLeq::new(Duration::from_secs(60));
    let mut next = Instant::now();
    let mut printed = 0;
    let mut problem = String::new();

    while args.count.is_none_or(|n| printed < n) {
        let Some(m) = &mut meter else {
            sleep(Duration::from_secs(2));
            match open(cli) {
                Ok(m) => {
                    eprintln!("slm: connected");
                    meter = Some(m);
                    next = Instant::now();
                    problem.clear();
                }
                Err(Error::NotFound) => {}
                // say why once, not every two seconds
                Err(e) if e.to_string() != problem => {
                    problem = e.to_string();
                    eprintln!("slm: {problem}");
                }
                Err(_) => {}
            }
            continue;
        };
        match m.measure() {
            Ok(reading) => {
                let now = Instant::now();
                let average = leq.add(now, reading.db(), reading.flags.weighting);
                let mut out = io::stdout().lock();
                if args.json {
                    writeln!(out, "{}", output::reading_json(&reading, Some(average)))?;
                } else {
                    writeln!(out, "{}", output::reading_line(&reading, average))?;
                }
                out.flush()?;
                printed += 1;
                // keep to the grid without catching up on missed readings
                next += interval;
                next = next.max(now);
                sleep(next.saturating_duration_since(now));
            }
            // a gap is a gap: nothing is written to standard output
            Err(e) => {
                eprintln!("slm: {e}. Reconnecting ...");
                meter = None;
            }
        }
    }
    Ok(())
}

fn config(cli: &Cli, args: &ConfigArgs) -> Result {
    let change = SettingsChange {
        weighting: args.weighting.map(|w| match w {
            WeightingArg::A => Weighting::A,
            WeightingArg::C => Weighting::C,
        }),
        response: args.response.map(|r| match r {
            ResponseArg::Fast => Response::Fast,
            ResponseArg::Slow => Response::Slow,
        }),
        range: args.range.and_then(|r| Range::new(r as u8)),
        max_hold: args.max_hold.map(|v| v == OnOff::On),
    };
    let mut meter = open(cli)?;
    let (flags, error) = if change.is_empty() {
        (meter.measure()?.flags, None)
    } else {
        match meter.configure(change) {
            Ok(flags) => (flags, None),
            Err(e @ Error::SettingsNotApplied { actual, .. }) => (actual, Some(e)),
            Err(e) => return Err(e.into()),
        }
    };
    write!(io::stdout().lock(), "{}", output::settings_text(flags))?;
    error.map_or(Ok(()), |e| Err(e.into()))
}

fn dump(cli: &Cli, args: &DumpArgs) -> Result {
    let mut meter = open(cli)?;
    // create the file before the download, so that a long one is not wasted
    let file = args.output.as_deref().map(|p| create(p, args.force)).transpose()?;
    let progress = io::stderr().is_terminal();
    let sessions = meter.download(|bytes| {
        if progress && bytes % 800 == 0 {
            eprint!("\r{} kB received", bytes / 1000);
        }
    });
    if progress {
        eprint!("\r                    \r");
    }
    let sessions = match (sessions, &args.output) {
        (Ok(s), _) => s,
        (Err(e), Some(path)) if !args.force => {
            // remove the empty file created above
            let _ = std::fs::remove_file(path);
            return Err(e.into());
        }
        (Err(e), _) => return Err(e.into()),
    };
    let mut out: BufWriter<Box<dyn Write>> = BufWriter::new(match file {
        Some(f) => Box::new(f),
        None => Box::new(io::stdout().lock()),
    });
    match args.format {
        DumpFormat::Csv => output::sessions_csv(&mut out, &sessions)?,
        DumpFormat::Json => output::sessions_json(&mut out, &sessions)?,
    }
    out.flush()?;
    let samples: usize = sessions.iter().map(|s| s.samples.len()).sum();
    match sessions.len() {
        // seen on a real meter: the memory looks empty until the recording ends
        0 => eprintln!("no recordings. If one is still running on the meter, stop it first"),
        1 => eprintln!("1 recording, {samples} samples"),
        n => eprintln!("{n} recordings, {samples} samples"),
    }
    Ok(())
}

/// Never truncates an existing file before the download has succeeded.
fn create(path: &Path, force: bool) -> Result<Box<dyn Write>> {
    if force {
        return Ok(Box::new(LazyFile { path: path.to_owned(), file: None }));
    }
    match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(f) => Ok(Box::new(f)),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            Err(format!("{} already exists, use --force to overwrite it", path.display()).into())
        }
        Err(e) => Err(format!("cannot create {}: {e}", path.display()).into()),
    }
}

/// Replaces the file on the first write.
struct LazyFile {
    path: PathBuf,
    file: Option<std::fs::File>,
}

impl Write for LazyFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.file.is_none() {
            self.file = Some(std::fs::File::create(&self.path)?);
        }
        self.file.as_mut().expect("just created").write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().map_or(Ok(()), Write::flush)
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
