//! Access to the meter, and measurements in the background.
//!
//! One thread does everything that needs the meter, one thing after the other.
//! The meter gives a single stream of readings; a measurement is a part of it.
//! The connection is only open during a request or a measurement, so that the
//! agent does not block other programs the rest of the time.

use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use slm_api::csv;
use slm_api::protocol::Response;
use tokio::sync::oneshot;

use super::files::{Folder, MAX_HOLD, Row, link};
use crate::output::Reading;
use crate::{Cli, Source, measure as read_meter};

pub const MAX_RUNNING: usize = 10;
/// How often to ask the service for new readings, or for a missing meter.
const POLL: Duration = Duration::from_secs(1);
/// A measurement may end this much earlier, instead of reading once more.
const TOLERANCE: Duration = Duration::from_millis(50);

pub type Job = Box<dyn FnOnce(&mut Worker) + Send>;

/// Names of the measurements that are running, for the list of files.
pub type RunningNames = Arc<Mutex<Vec<String>>>;

/// A finished measurement.
pub struct Measured {
    pub rows: Vec<Row>,
    pub started: f64,
    pub ended: f64,
}

/// How a measurement with a file ended.
#[derive(Debug, Clone)]
pub struct Ended {
    pub started: f64,
    pub ended: f64,
    pub by: String,
}

enum Target {
    /// Somebody waits for the result.
    Reply {
        rows: Vec<Row>,
        reply: oneshot::Sender<Result<Measured, String>>,
    },
    File {
        name: String,
        file: File,
    },
}

struct Running {
    started: f64,
    /// Independent of changes to the clock.
    deadline: Instant,
    extended: bool,
    target: Target,
}

pub struct Worker {
    cli: Cli,
    source: Option<Source>,
    running: Vec<Running>,
    names: RunningNames,
    ended: HashMap<String, Ended>,
    next: Instant,
    /// Time of the newest reading from the service.
    newest: f64,
}

/// Starts the thread. It ends when all senders are gone.
pub fn start(cli: Cli) -> (Sender<Job>, RunningNames) {
    let (jobs, incoming) = channel();
    let names = RunningNames::default();
    let shared = names.clone();
    // the connection to the meter never leaves the thread
    thread::spawn(move || {
        let mut worker = Worker {
            cli,
            source: None,
            running: Vec::new(),
            names: shared,
            ended: HashMap::new(),
            next: Instant::now(),
            newest: 0.0,
        };
        worker.run(&incoming);
    });
    (jobs, names)
}

impl Worker {
    fn run(&mut self, incoming: &Receiver<Job>) {
        loop {
            let job = if self.running.is_empty() {
                incoming.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                incoming.recv_timeout(self.wake().saturating_duration_since(Instant::now()))
            };
            match job {
                Ok(job) => job(self),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.advance();
            // a new simulated meter would forget its settings
            if self.running.is_empty() && !self.cli.sim {
                self.source = None;
            }
        }
    }

    fn wake(&self) -> Instant {
        self.running.iter().map(|m| m.deadline).fold(self.next, Instant::min)
    }

    /// Uses the service or opens the meter.
    pub fn with<T>(
        &mut self,
        work: impl FnOnce(&mut Source) -> Result<T, String>,
    ) -> Result<T, String> {
        if self.source.is_none() {
            self.source = Some(Source::open(&self.cli).map_err(|e| e.to_string())?);
        }
        let result = work(self.source.as_mut().expect("just opened"));
        if result.is_err() && !self.cli.sim {
            self.source = None; // the connection may be broken
        }
        result
    }

    pub fn read(&mut self) -> Result<Reading, String> {
        self.with(|source| source.read().map_err(|e| e.to_string()))
    }

    // ---------- measurements

    /// Measures into memory.
    pub fn measure(&mut self, time: Duration, reply: oneshot::Sender<Result<Measured, String>>) {
        match self.check() {
            Ok(()) => self.begin(slm_core::now(), time, Target::Reply { rows: Vec::new(), reply }),
            // fails only if nobody waits any more
            Err(e) => drop(reply.send(Err(e))),
        }
    }

    /// Measures into a new file. Returns its name and the start.
    pub fn start(&mut self, folder: &Folder, limit: Duration) -> Result<(String, f64), String> {
        if self.names().len() >= MAX_RUNNING {
            return Err(format!("{MAX_RUNNING} measurements are running: {}", self.links()));
        }
        self.check()?;
        let started = slm_core::now();
        let (name, file) = folder.create_measurement(started)?;
        self.begin(started, limit, Target::File { name: name.clone(), file });
        Ok((name, started))
    }

    /// Stops a measurement, or tells how it ended before. `None` if this program
    /// did not start it.
    pub fn stop(&mut self, name: &str) -> Option<Ended> {
        if self.position(name).is_some() {
            if matches!(self.source, Some(Source::Service(_))) {
                self.take_readings(); // the newest ones
            }
            // writing them may have failed
            if let Some(i) = self.position(name) {
                self.end(i, "request");
            }
        }
        self.ended.get(name).cloned()
    }

    /// An error while measurements are running.
    pub fn check_idle(&self) -> Result<(), String> {
        if self.running.is_empty() {
            return Ok(());
        }
        let links = self.links();
        let which = if links.is_empty() { "by the tool measure" } else { &links };
        Err(format!("not possible while measurements are running: {which}"))
    }

    fn names(&self) -> Vec<String> {
        let name = |m: &Running| match &m.target {
            Target::File { name, .. } => Some(name.clone()),
            Target::Reply { .. } => None,
        };
        self.running.iter().filter_map(name).collect()
    }

    fn links(&self) -> String {
        self.names().iter().map(|n| link(n)).collect::<Vec<_>>().join(", ")
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.running
            .iter()
            .position(|m| matches!(&m.target, Target::File { name: n, .. } if n == name))
    }

    /// Is there a meter that shows current levels?
    fn check(&mut self) -> Result<(), String> {
        if self.read()?.max_hold { Err(MAX_HOLD.into()) } else { Ok(()) }
    }

    fn begin(&mut self, started: f64, time: Duration, target: Target) {
        let now = Instant::now();
        if self.running.is_empty() {
            self.next = now;
            self.newest = started;
        }
        self.running.push(Running { started, deadline: now + time, extended: false, target });
        self.publish();
    }

    fn end(&mut self, index: usize, by: &str) {
        let Running { started, target, .. } = self.running.remove(index);
        let ended = slm_core::now();
        match target {
            // fails only if nobody waits any more
            Target::Reply { rows, reply } => {
                drop(reply.send(Ok(Measured { rows, started, ended })));
            }
            Target::File { name, .. } => {
                self.ended.insert(name, Ended { started, ended, by: by.into() });
            }
        }
        self.publish();
    }

    fn publish(&self) {
        *self.names.lock().unwrap() = self.names();
    }

    /// Reads and ends measurements when it is time.
    fn advance(&mut self) {
        // the agent has cancelled the request
        self.running
            .retain(|m| !matches!(&m.target, Target::Reply { reply, .. } if reply.is_closed()));
        let service = matches!(self.source, Some(Source::Service(_)));
        let now = Instant::now();
        let ends = |m: &Running| m.deadline <= now + TOLERANCE;
        if service {
            // its last readings may not have been fetched yet
            if now >= self.next || self.running.iter().any(ends) {
                self.take_readings();
            }
            self.end_due(now);
        } else {
            self.end_due(now);
            if now >= self.next && !self.running.is_empty() {
                self.take_readings();
            }
        }
    }

    fn end_due(&mut self, now: Instant) {
        let mut i = 0;
        while i < self.running.len() {
            let m = &mut self.running[i];
            if m.deadline > now + TOLERANCE {
                i += 1;
            } else if !m.extended
                && matches!(&m.target, Target::Reply { rows, .. } if rows.is_empty())
            {
                // a very short measurement can fall between two readings
                m.extended = true;
                m.deadline += POLL + POLL / 2;
            } else {
                self.end(i, "time limit");
            }
        }
    }

    fn take_readings(&mut self) {
        let newest = self.newest;
        let result = self.with(|source| match source {
            Source::Meter { meter, .. } => {
                let level = read_meter(meter).map_err(|e| e.to_string())?;
                // how often the meter has a new value
                let fast = level.flags.response == Response::Fast;
                let pause = Duration::from_millis(if fast { 500 } else { 1000 });
                Ok((vec![Row::new(&Reading::new(&level, None))], pause))
            }
            Source::Service(client) => {
                let path = format!("/v1/samples?from={}&limit=100000", csv::utc(newest));
                let list: Vec<Reading> =
                    serde_json::from_str(&client.get(&path)?).map_err(|e| e.to_string())?;
                let new = |r: &Row| r.time.is_some_and(|t| t > newest);
                Ok((list.iter().map(Row::new).filter(new).collect(), POLL))
            }
        });
        let now = Instant::now();
        match result {
            Ok((rows, pause)) => {
                // stays in step, but does not catch up after a break
                self.next += pause;
                if self.next < now {
                    self.next = now + pause;
                }
                if let Some(time) = rows.last().and_then(|r| r.time) {
                    self.newest = time;
                }
                self.distribute(&rows);
            }
            Err(e) => {
                self.next = now + POLL;
                self.interrupt(&e);
            }
        }
    }

    fn distribute(&mut self, new: &[Row]) {
        let mut failed = Vec::new();
        for (i, m) in self.running.iter_mut().enumerate() {
            // compares milliseconds with a more exact time
            let new = new.iter().filter(|r| r.time.is_some_and(|t| t > m.started - 0.001));
            match &mut m.target {
                Target::Reply { rows, .. } => rows.extend(new.cloned()),
                Target::File { file, .. } => {
                    let text: String = new.map(Row::line).collect();
                    if let Err(e) = file.write_all(text.as_bytes()) {
                        failed.push((i, format!("error: cannot write the file: {e}")));
                    }
                }
            }
        }
        for (i, problem) in failed.into_iter().rev() {
            self.end(i, &problem);
        }
    }

    /// Without the meter, short measurements fail and the others wait for it.
    fn interrupt(&mut self, problem: &str) {
        let (short, long): (Vec<_>, Vec<_>) = std::mem::take(&mut self.running)
            .into_iter()
            .partition(|m| matches!(m.target, Target::Reply { .. }));
        self.running = long;
        for m in short {
            if let Target::Reply { reply, .. } = m.target {
                // fails only if nobody waits any more
                let _ = reply.send(Err(format!("the measurement was interrupted: {problem}")));
            }
        }
    }
}
