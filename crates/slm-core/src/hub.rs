use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use slm_api::protocol::{Flags, Response, Session};
use slm_api::{Event, Level, Request, Settings, Stats};
use slm_device::{Error, Meter, SettingsChange, Transport};

use crate::{Store, now};

pub type AnyMeter = Meter<Box<dyn Transport>>;
/// Finds and opens the meter. Called again whenever it is missing.
pub type Opener = Box<dyn Fn() -> Result<AnyMeter, Error> + Send>;
/// Gets every event and returns false when no longer interested.
type Subscriber = Box<dyn Fn(&Event) -> bool + Send>;

/// Readings sent to a new subscriber.
const HISTORY_SECONDS: f64 = 3600.0;

pub struct Config {
    /// Name of the meter for people.
    pub name: String,
    pub open: Opener,
    pub store: Store,
    /// Time between readings. By default as often as the meter has new values.
    pub interval: Option<Duration>,
    /// Applied as soon as a meter is connected.
    pub settings: Settings,
}

/// The current state.
#[derive(Debug, Clone, Default)]
pub struct Status {
    pub name: String,
    pub connected: bool,
    /// Why the meter cannot be used, unless none is plugged in.
    pub problem: Option<String>,
    /// The newest reading, possibly from before the connection was lost.
    pub latest: Option<Level>,
    /// Statistics of the last 60 seconds.
    pub last_minute: Option<Stats>,
}

struct Shared {
    status: Mutex<Status>,
    subscribers: Mutex<Vec<Subscriber>>,
    store: Store,
}

enum Job {
    Configure(Settings, Option<Sender<Result<Flags, String>>>),
    Import(Option<Sender<Result<Vec<Session>, String>>>),
}

/// Continuous measurement. Stops when dropped.
pub struct Hub {
    jobs: Sender<Job>,
    shared: Arc<Shared>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Hub {
    pub fn start(config: Config) -> Self {
        let shared = Arc::new(Shared {
            status: Mutex::new(Status { name: config.name, ..Default::default() }),
            subscribers: Mutex::new(Vec::new()),
            store: config.store,
        });
        let (jobs, incoming) = channel();
        // explains why readings are missing before this moment
        if let Err(e) = shared.store.log(now(), "started", "measurement started") {
            eprintln!("slm: cannot store events: {e}");
        }
        let (open, interval, wanted) = (config.open, config.interval, config.settings);
        let worker_shared = shared.clone();
        // the meter is created in its thread and never leaves it
        thread::spawn(move || {
            let worker = Worker {
                open,
                interval,
                wanted,
                meter: None,
                minute: VecDeque::new(),
                store_works: true,
                shared: worker_shared,
            };
            worker.run(&incoming);
        });
        Self { jobs, shared }
    }

    pub fn status(&self) -> Status {
        lock(&self.shared.status).clone()
    }

    pub fn store(&self) -> &Store {
        &self.shared.store
    }

    /// Sends the recent history and the current state, then every new event.
    pub fn subscribe(&self, subscriber: impl Fn(&Event) -> bool + Send + 'static) {
        // holding this lock keeps new events back until the state was sent
        let mut subscribers = lock(&self.shared.subscribers);
        let status = self.status();
        let to = now() + 1.0;
        let history = self.shared.store.levels(to - HISTORY_SECONDS, to, 10_000);
        let state = if status.connected {
            Event::Connected { name: status.name }
        } else {
            Event::Disconnected { problem: status.problem }
        };
        if subscriber(&Event::History(history.unwrap_or_default())) && subscriber(&state) {
            subscribers.push(Box::new(subscriber));
        }
    }

    /// The result arrives as an event.
    pub fn request(&self, request: Request) {
        let job = match request {
            Request::Configure(settings) => Job::Configure(settings, None),
            Request::Import => Job::Import(None),
        };
        // the worker lives as long as this object
        let _ = self.jobs.send(job);
    }

    /// Changes settings and waits for the meter to confirm them.
    pub fn configure(&self, settings: Settings) -> Result<Flags, String> {
        let (reply, result) = channel();
        let _ = self.jobs.send(Job::Configure(settings, Some(reply)));
        result
            .recv_timeout(Duration::from_secs(15))
            .unwrap_or_else(|_| Err("the meter is busy, please try again".into()))
    }

    /// Downloads the recordings of the meter, which can take minutes.
    pub fn import(&self) -> Result<Vec<Session>, String> {
        let (reply, result) = channel();
        let _ = self.jobs.send(Job::Import(Some(reply)));
        result
            .recv_timeout(Duration::from_secs(600))
            .unwrap_or_else(|_| Err("the download took too long".into()))
    }
}

/// The only thread that uses the meter.
struct Worker {
    open: Opener,
    interval: Option<Duration>,
    /// Restored after a reconnect, because the meter forgets its settings when
    /// it is switched off.
    wanted: Settings,
    meter: Option<AnyMeter>,
    minute: VecDeque<Level>,
    store_works: bool,
    shared: Arc<Shared>,
}

impl Worker {
    fn run(mut self, jobs: &Receiver<Job>) {
        let mut next = Instant::now();
        let mut next_prune = Instant::now();
        loop {
            let pause = match self.measure() {
                Ok(level) => self.interval.unwrap_or(match level.flags.response {
                    // how often a real meter has a new value
                    Response::Fast => Duration::from_millis(500),
                    Response::Slow => Duration::from_secs(1),
                }),
                Err(e) => {
                    self.lost(&e);
                    Duration::from_secs(1)
                }
            };
            if Instant::now() >= next_prune {
                let result = self.shared.store.prune(now()).map(drop);
                self.stored(result);
                next_prune = Instant::now() + Duration::from_secs(3600);
            }
            next = (next + pause).max(Instant::now());
            loop {
                match jobs.recv_timeout(next.saturating_duration_since(Instant::now())) {
                    Ok(job) => self.handle(job),
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
    }

    /// Takes one reading and tells everyone.
    fn measure(&mut self) -> Result<Level, Error> {
        let is_new = self.meter.is_none();
        if is_new {
            self.meter = Some((self.open)()?);
        }
        let meter = self.meter.as_mut().expect("opened above");
        let mut reading = meter.measure()?;
        if is_new {
            let change = to_change(self.wanted);
            if !change.is_empty() && !reading.flags.same_settings(change.apply_to(reading.flags)) {
                match meter.configure(change) {
                    Ok(_) => reading = meter.measure()?,
                    Err(Error::SettingsNotApplied { .. }) => {
                        self.event("settings", "the meter refused the previous settings");
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        let level = Level { time: now(), tenths_db: reading.tenths_db, flags: reading.flags };
        self.connected(&level);
        self.publish(level);
        Ok(level)
    }

    fn connected(&mut self, level: &Level) {
        let name = {
            let mut status = lock(&self.shared.status);
            if status.connected {
                None
            } else {
                status.connected = true;
                status.problem = None;
                Some(status.name.clone())
            }
        };
        if let Some(name) = name {
            self.event("connected", &describe(level.flags));
            self.tell(&Event::Connected { name });
        }
    }

    fn lost(&mut self, error: &Error) {
        self.meter = None;
        let problem = (!matches!(error, Error::NotFound)).then(|| error.to_string());
        let (was_connected, news) = {
            let mut status = lock(&self.shared.status);
            let was_connected = status.connected;
            let news = was_connected || status.problem != problem;
            status.connected = false;
            status.problem.clone_from(&problem);
            status.last_minute = None;
            (was_connected, news)
        };
        self.minute.clear();
        if news {
            // one log entry per interruption, although the reason may change
            if was_connected || problem.is_some() {
                self.event("disconnected", problem.as_deref().unwrap_or("no meter found"));
            }
            self.tell(&Event::Disconnected { problem });
        }
    }

    fn publish(&mut self, level: Level) {
        let f = level.flags;
        let previous = lock(&self.shared.status).latest.map(|l| l.flags);
        if previous.is_some_and(|p| !p.same_settings(f)) {
            self.event("settings", &describe(f));
        }
        // also follows the buttons on the meter; MAX hold is never restored
        self.wanted = Settings {
            weighting: Some(f.weighting),
            response: Some(f.response),
            range: f.range.limits().map(|_| f.range),
            max_hold: None,
        };
        self.minute.push_back(level);
        while self.minute.front().is_some_and(|l| l.time <= level.time - 60.0) {
            self.minute.pop_front();
        }
        {
            let mut status = lock(&self.shared.status);
            status.latest = Some(level);
            status.last_minute = Stats::of_newest(self.minute.iter().rev());
        }
        let result = self.shared.store.add_level(&level);
        self.stored(result);
        self.tell(&Event::Level(level));
    }

    fn handle(&mut self, job: Job) {
        match job {
            Job::Configure(settings, reply) => {
                let result = self.configure(settings).map_err(|e| e.to_string());
                if let (Err(message), None) = (&result, &reply) {
                    self.tell(&Event::Failed(message.clone()));
                }
                if let Some(reply) = reply {
                    // fails only if nobody waits any more
                    let _ = reply.send(result);
                }
            }
            Job::Import(reply) => {
                let result = self.import().map_err(|e| e.to_string());
                match (reply, result) {
                    (Some(reply), result) => drop(reply.send(result)),
                    (None, Ok(_)) => {}
                    (None, Err(message)) => self.tell(&Event::Failed(message)),
                }
            }
        }
    }

    fn configure(&mut self, settings: Settings) -> Result<Flags, Error> {
        let meter = self.meter.as_mut().ok_or(Error::NotFound)?;
        let result = meter.configure(to_change(settings));
        // shows the effect at once, also if only a part was accepted
        self.measure()?;
        result
    }

    fn import(&mut self) -> Result<Vec<Session>, Error> {
        let meter = self.meter.as_mut().ok_or(Error::NotFound)?;
        let shared = &self.shared;
        let mut shown = 0;
        let sessions: Vec<Session> = meter.download(|bytes| {
            if bytes >= shown + 200 {
                shown = bytes;
                tell(shared, &Event::ImportProgress(bytes));
            }
        })?;
        match self.shared.store.add_recordings(now(), &sessions) {
            Ok(new) => self.event("import", &format!("{} recordings, {new} new", sessions.len())),
            Err(e) => self.stored(Err(e)),
        }
        self.tell(&Event::Imported(sessions.clone()));
        Ok(sessions)
    }

    fn tell(&self, event: &Event) {
        tell(&self.shared, event);
    }

    fn event(&mut self, kind: &str, detail: &str) {
        let result = self.shared.store.log(now(), kind, detail);
        self.stored(result);
    }

    /// A full disk must not stop the live display.
    fn stored(&mut self, result: Result<(), crate::StoreError>) {
        match result {
            Ok(()) => self.store_works = true,
            Err(e) if self.store_works => {
                self.store_works = false;
                eprintln!("slm: cannot store readings: {e}");
                self.tell(&Event::Failed(format!("Readings cannot be stored: {e}")));
            }
            Err(_) => {}
        }
    }
}

fn tell(shared: &Shared, event: &Event) {
    lock(&shared.subscribers).retain(|s| s(event));
}

fn to_change(s: Settings) -> SettingsChange {
    SettingsChange {
        weighting: s.weighting,
        response: s.response,
        range: s.range,
        max_hold: s.max_hold,
    }
}

fn describe(f: Flags) -> String {
    let range = slm_api::range_text(f.range);
    let hold = if f.max_hold { ", MAX hold" } else { "" };
    format!("dB({}), {}, {range} dB{hold}", f.weighting.as_str(), f.response.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use slm_api::protocol::Weighting;
    use slm_device::SimTransport;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A meter that can be unplugged and forgets its settings then.
    fn start(plugged: &Arc<AtomicBool>, settings: Settings) -> Hub {
        struct Pluggable(SimTransport, Arc<AtomicBool>);
        impl Transport for Pluggable {
            fn write(&mut self, r: &slm_api::protocol::Report) -> std::io::Result<()> {
                if !self.1.load(Ordering::Relaxed) {
                    return Err(std::io::ErrorKind::BrokenPipe.into());
                }
                self.0.write(r)
            }
            fn read(&mut self, t: Duration) -> std::io::Result<Option<slm_api::protocol::Report>> {
                self.0.read(t)
            }
        }
        let plugged = plugged.clone();
        Hub::start(Config {
            name: "test".into(),
            open: Box::new(move || {
                if !plugged.load(Ordering::Relaxed) {
                    return Err(Error::NotFound);
                }
                let t = Pluggable(SimTransport::new(1), plugged.clone());
                Ok(Meter::new(Box::new(t) as Box<dyn Transport>))
            }),
            store: Store::in_memory().unwrap(),
            interval: Some(Duration::from_millis(20)),
            settings,
        })
    }

    fn subscribe(hub: &Hub) -> Receiver<Event> {
        let (tx, rx) = channel();
        hub.subscribe(move |e| tx.send(e.clone()).is_ok());
        rx
    }

    fn wait(rx: &Receiver<Event>, what: impl Fn(&Event) -> bool) -> Event {
        loop {
            let e = rx.recv_timeout(Duration::from_secs(5)).expect("event");
            if what(&e) {
                return e;
            }
        }
    }

    #[test]
    fn measures_stores_and_imports() {
        let hub = start(&Arc::new(AtomicBool::new(true)), Settings::default());
        let rx = subscribe(&hub);
        wait(&rx, |e| matches!(e, Event::Level(_)));
        let flags = hub.configure(Settings { weighting: Some(Weighting::C), ..Default::default() });
        assert_eq!(flags.unwrap().weighting, Weighting::C);
        hub.request(Request::Import);
        let Event::Imported(list) = wait(&rx, |e| matches!(e, Event::Imported(_))) else {
            unreachable!()
        };
        assert_eq!(list.len(), 3);
        let status = hub.status();
        assert!(status.connected && status.last_minute.is_some());
        assert!(!hub.store().levels(0.0, now() + 1.0, 100).unwrap().is_empty());
        // a new subscriber first gets the past
        assert!(matches!(subscribe(&hub).recv().unwrap(), Event::History(h) if !h.is_empty()));
    }

    #[test]
    fn restores_the_settings_after_the_meter_was_switched_off() {
        let plugged = Arc::new(AtomicBool::new(true));
        let slow = Settings { response: Some(Response::Slow), ..Default::default() };
        let hub = start(&plugged, slow);
        let rx = subscribe(&hub);
        let is_slow =
            |e: &Event| matches!(e, Event::Level(l) if l.flags.response == Response::Slow);
        wait(&rx, is_slow);
        plugged.store(false, Ordering::Relaxed);
        wait(&rx, |e| matches!(e, Event::Disconnected { .. }));
        assert!(!hub.status().connected);
        assert!(hub.configure(slow).is_err());
        // long enough to notice that the meter is gone, not only that reading failed
        thread::sleep(Duration::from_millis(1500));
        plugged.store(true, Ordering::Relaxed);
        // the first reading after the reconnect is already slow
        let level = wait(&rx, |e| matches!(e, Event::Level(_)));
        assert!(is_slow(&level));
        let kinds: Vec<_> =
            hub.store().events(0.0, now() + 1.0).unwrap().into_iter().map(|e| e.kind).collect();
        assert_eq!(kinds.iter().filter(|k| *k == "connected").count(), 2);
        assert_eq!(kinds.iter().filter(|k| *k == "disconnected").count(), 1);
    }
}
