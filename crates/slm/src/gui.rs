//! Connects the graphical interface directly to a meter.
//!
//! This stands in for the background service, which does not exist yet.

use std::fs::OpenOptions;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use slm_device::{Error, SettingsChange};
use slm_ui::{Backend, Event, Level, Request};

use crate::{AnyMeter, output};

const INTERVAL: Duration = Duration::from_secs(1);

type Opener = Box<dyn Fn() -> Result<AnyMeter, Error> + Send>;

/// Opens the window. `open` is called again whenever the meter is missing.
pub fn run(name: String, open: Opener) -> Result<(), String> {
    slm_ui::run(move |ctx| {
        let ctx = ctx.clone();
        Box::new(Local::start(name, open, move || ctx.request_repaint()))
    })
}

struct Local {
    requests: Sender<Request>,
    events: Receiver<Event>,
}

impl Local {
    fn start(name: String, open: Opener, wake: impl Fn() + Send + 'static) -> Self {
        let (requests, incoming) = channel();
        let (outgoing, events) = channel();
        let send = move |event| {
            // fails only after the window was closed
            let _ = outgoing.send(event);
            wake();
        };
        thread::spawn(move || Worker { name, open, meter: None, send }.run(&incoming));
        Self { requests, events }
    }
}

impl Backend for Local {
    fn request(&mut self, request: Request) {
        // the worker only stops together with this object
        let _ = self.requests.send(request);
    }

    fn next_event(&mut self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

/// The only thread that uses the meter.
struct Worker<F> {
    name: String,
    open: Opener,
    meter: Option<AnyMeter>,
    send: F,
}

impl<F: Fn(Event)> Worker<F> {
    fn run(mut self, requests: &Receiver<Request>) {
        let mut connected = false;
        let mut problem = None;
        let mut next = Instant::now();
        loop {
            match self.measure() {
                Ok(level) => {
                    if !connected {
                        connected = true;
                        (self.send)(Event::Connected { name: self.name.clone() });
                    }
                    (self.send)(Event::Level(level));
                }
                Err(e) => {
                    self.meter = None;
                    let text = (!matches!(e, Error::NotFound)).then(|| e.to_string());
                    if connected || problem != text {
                        connected = false;
                        problem = text.clone();
                        (self.send)(Event::Disconnected { problem: text });
                    }
                }
            }
            next = (next + INTERVAL).max(Instant::now());
            loop {
                match requests.recv_timeout(next.saturating_duration_since(Instant::now())) {
                    Ok(request) => self.handle(request),
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
    }

    fn meter(&mut self) -> Result<&mut AnyMeter, Error> {
        if self.meter.is_none() {
            self.meter = Some((self.open)()?);
        }
        Ok(self.meter.as_mut().expect("just opened"))
    }

    fn measure(&mut self) -> Result<Level, Error> {
        let reading = self.meter()?.measure()?;
        let time = jiff::Timestamp::now().as_microsecond() as f64 / 1e6;
        Ok(Level { time, tenths_db: reading.tenths_db, flags: reading.flags })
    }

    fn handle(&mut self, request: Request) {
        let result = match request {
            Request::SetWeighting(w) => {
                self.configure(SettingsChange { weighting: Some(w), ..Default::default() })
            }
            Request::SetResponse(r) => {
                self.configure(SettingsChange { response: Some(r), ..Default::default() })
            }
            Request::Import => self.import(),
            Request::SaveLevels(levels) => {
                return self.save("levels", |out| output::levels_csv(out, &levels));
            }
            Request::SaveRecordings(sessions) => {
                return self.save("recordings", |out| output::sessions_csv(out, &sessions));
            }
        };
        match result {
            // shows the effect at once
            Ok(()) => {
                if let Some(Ok(level)) = self.meter.is_some().then(|| self.measure()) {
                    (self.send)(Event::Level(level));
                }
            }
            Err(e) => (self.send)(Event::Failed(e.to_string())),
        }
    }

    fn configure(&mut self, change: SettingsChange) -> Result<(), Error> {
        self.meter()?.configure(change).map(drop)
    }

    fn import(&mut self) -> Result<(), Error> {
        self.meter()?;
        let Self { meter, send, .. } = self;
        let mut shown = 0;
        let sessions = meter.as_mut().expect("just opened").download(|bytes| {
            if bytes >= shown + 200 {
                shown = bytes;
                send(Event::ImportProgress(bytes));
            }
        })?;
        send(Event::Imported(sessions));
        Ok(())
    }

    fn save(
        &self,
        kind: &str,
        write: impl FnOnce(&mut BufWriter<std::fs::File>) -> io::Result<()>,
    ) {
        let path = download_dir()
            .join(format!("sound-{kind}-{}.csv", jiff::Zoned::now().strftime("%Y-%m-%d-%H%M%S")));
        let saved = (|| {
            let mut out =
                BufWriter::new(OpenOptions::new().write(true).create_new(true).open(&path)?);
            write(&mut out)?;
            out.flush()
        })();
        (self.send)(match saved {
            Ok(()) => Event::Saved(path.display().to_string()),
            Err(e) => Event::Failed(format!("Cannot save {}: {e}", path.display())),
        });
    }
}

fn download_dir() -> PathBuf {
    dirs::download_dir().or_else(dirs::home_dir).filter(|p| p.is_dir()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use slm_device::protocol::Weighting;
    use slm_device::{Meter, SimTransport, Transport};

    fn opener() -> Opener {
        Box::new(|| Ok(Meter::new(Box::new(SimTransport::new(1)) as Box<dyn Transport>)))
    }

    fn next(b: &Local) -> Event {
        b.events.recv_timeout(Duration::from_secs(5)).unwrap()
    }

    #[test]
    fn reports_levels_changes_settings_and_imports() {
        let mut b = Local::start("test".into(), opener(), || {});
        assert_eq!(next(&b), Event::Connected { name: "test".into() });
        assert!(matches!(next(&b), Event::Level(l) if l.flags.weighting == Weighting::A));
        b.request(Request::SetWeighting(Weighting::C));
        assert!(matches!(next(&b), Event::Level(l) if l.flags.weighting == Weighting::C));
        b.request(Request::Import);
        let sessions = loop {
            match next(&b) {
                Event::Imported(s) => break s,
                Event::Level(_) | Event::ImportProgress(_) => {}
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(sessions.len(), 3);
    }

    #[test]
    fn a_missing_meter_is_reported_once_without_a_problem() {
        let b = Local::start("test".into(), Box::new(|| Err(Error::NotFound)), || {});
        assert!(b.events.recv_timeout(Duration::from_millis(1500)).is_err());
    }
}
