use std::io;
use std::time::{Duration, Instant};

use slm_protocol::{
    Command, Flags, HistoryParser, Padding, Range, Reading, Report, Response, Session, Weighting,
    is_history_ack, is_history_start, is_settings_ack,
};

use crate::{Error, Transport};

/// How long to wait for a reply and how often to ask.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub reply_timeout: Duration,
    pub attempts: u32,
}

impl Default for Timing {
    /// Same values as the vendor app.
    fn default() -> Self {
        Self { reply_timeout: Duration::from_millis(400), attempts: 5 }
    }
}

/// The settings to change. `None` keeps the current value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SettingsChange {
    pub weighting: Option<Weighting>,
    pub response: Option<Response>,
    pub range: Option<Range>,
    pub max_hold: Option<bool>,
}

impl SettingsChange {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The settings after the change.
    pub fn apply_to(self, flags: Flags) -> Flags {
        Flags {
            low_battery: false,
            weighting: self.weighting.unwrap_or(flags.weighting),
            response: self.response.unwrap_or(flags.response),
            range: self.range.unwrap_or(flags.range),
            max_hold: self.max_hold.unwrap_or(flags.max_hold),
        }
    }
}

/// A sound level meter.
pub struct Meter<T> {
    transport: T,
    timing: Timing,
}

impl<T: Transport> Meter<T> {
    pub fn new(transport: T) -> Self {
        Self::with_timing(transport, Timing::default())
    }

    pub fn with_timing(transport: T, timing: Timing) -> Self {
        Self { transport, timing }
    }

    /// Reads the current level and settings.
    pub fn measure(&mut self) -> Result<Reading, Error> {
        self.discard_old_replies()?;
        // Some GM1356 meters ignored a repeated identical request, so retries
        // alternate the padding (docs/PROTOCOL.md, section 4.1).
        let commands = [Command::Measure(Padding::Zero), Command::Measure(Padding::Hash)];
        self.request(&commands, self.timing.attempts, "current level", Reading::decode)
    }

    /// Changes settings and returns what the meter reports afterwards.
    pub fn configure(&mut self, change: SettingsChange) -> Result<Flags, Error> {
        let wanted = change.apply_to(self.measure()?.flags);
        let accept = |r| is_settings_ack(&r).then_some(());
        let command = [Command::WriteSettings(wanted)];
        self.request(&command, self.timing.attempts, "settings", accept)?;
        let actual = self.measure()?.flags;
        if actual.same_settings(wanted) {
            Ok(actual)
        } else {
            Err(Error::SettingsNotApplied { wanted, actual })
        }
    }

    /// Downloads all recordings. `progress` gets the number of bytes so far;
    /// the total is not known in advance.
    pub fn download(&mut self, mut progress: impl FnMut(usize)) -> Result<Vec<Session>, Error> {
        self.discard_old_replies()?;
        let accept = |r| is_history_ack(&r).then_some(());
        let attempts = self.timing.attempts.max(10);
        self.request(&[Command::HistoryBegin], attempts, "start of download", accept)?;

        let mut parser = HistoryParser::new();
        let mut received = 0;
        let mut last_had_ff = false;
        while !parser.is_done() {
            let first = received == 0;
            // before the first block, skip left-over replies
            let accept = |r| (!first || is_history_start(&r)).then_some(r);
            let command = Command::HistoryNext(if first { Padding::Hash } else { Padding::Zero });
            let block = match self.request(&[command], self.timing.attempts, "recordings", accept) {
                Ok(block) => block,
                // the vendor app accepts any FF as the end; do so only if nothing follows
                Err(Error::NoReply(_)) if last_had_ff => break,
                Err(e) => return Err(e),
            };
            last_had_ff = block.contains(&0xFF);
            parser.feed(&block)?;
            received += block.len();
            progress(received);
        }
        self.discard_old_replies()?;
        Ok(parser.into_sessions())
    }

    /// Late replies would otherwise be taken for the answer to the next request.
    fn discard_old_replies(&mut self) -> Result<(), Error> {
        for _ in 0..64 {
            if self.transport.read(Duration::from_millis(1))?.is_none() {
                break;
            }
        }
        Ok(())
    }

    /// Sends the commands in turn until `accept` recognises a reply.
    fn request<R>(
        &mut self,
        commands: &[Command],
        attempts: u32,
        what: &'static str,
        accept: impl Fn(Report) -> Option<R>,
    ) -> Result<R, Error> {
        let mut failure = None;
        let mut restart = false;
        for command in commands.iter().cycle().take(attempts as usize) {
            // Right after switch-on, a real meter ignores the first request and
            // then blocks further writes until the connection is opened again.
            // Not during a download, whose position must not be lost.
            if std::mem::take(&mut restart) {
                self.transport.restart()?;
            }
            match self.transport.write(&command.encode()) {
                Ok(()) => failure = None,
                // a meter that has just been switched on may not accept requests yet
                Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                    failure = Some(e);
                    restart = true;
                    continue;
                }
                Err(e) => return Err(e.into()),
            }
            let deadline = Instant::now() + self.timing.reply_timeout;
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                match self.transport.read(left)? {
                    None => break,
                    Some(report) => {
                        if let Some(result) = accept(report) {
                            return Ok(result);
                        }
                    }
                }
            }
            restart = !matches!(command, Command::HistoryNext(_));
        }
        Err(failure.map_or(Error::NoReply(what), Error::Io))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SimFaults, SimTransport};

    fn meter(faults: SimFaults, seed: u64) -> Meter<SimTransport> {
        let timing = Timing { reply_timeout: Duration::from_millis(3), attempts: 40 };
        Meter::with_timing(SimTransport::new(seed).with_faults(faults), timing)
    }

    #[test]
    fn measure_configure_and_download() {
        let mut m = meter(SimFaults::default(), 1);
        let r = m.measure().unwrap();
        assert!((30.0..=130.0).contains(&r.db()));
        let change = SettingsChange { weighting: Some(Weighting::C), ..Default::default() };
        let flags = m.configure(change).unwrap();
        assert_eq!((flags.weighting, flags.response), (Weighting::C, r.flags.response));
        assert_eq!(m.download(|_| {}).unwrap(), m.transport.recordings());
        // the memory can be read again from the start
        assert_eq!(m.download(|_| {}).unwrap(), m.transport.recordings());
    }

    #[test]
    fn requests_use_the_same_bytes_as_the_vendor_app() {
        let mut m = meter(SimFaults::default(), 2);
        m.measure().unwrap();
        m.download(|_| {}).unwrap();
        let sent = m.transport.sent();
        assert_eq!(sent[0], [0xB3, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(sent[1], [0xB5, 35, 35, 35, 35, 35, 35, 35]);
        assert_eq!(sent[2], [0xC4, 35, 35, 35, 35, 35, 35, 35]);
        assert!(sent.len() > 4 && sent[3..].iter().all(|s| *s == [0xC4, 0, 0, 0, 0, 0, 0, 0]));
    }

    #[test]
    fn survives_lost_and_late_replies() {
        for seed in 0..50 {
            let mut m = meter(SimFaults { lost: 0.2, late: 0.2, ..Default::default() }, seed);
            m.measure().unwrap();
            let change = SettingsChange { response: Some(Response::Slow), ..Default::default() };
            assert_eq!(m.configure(change).unwrap().response, Response::Slow);
            assert_eq!(m.download(|_| {}).unwrap(), m.transport.recordings());
        }
    }

    #[test]
    fn meter_that_ignores_repeated_requests() {
        let mut m = meter(SimFaults { ignore_repeated: true, ..Default::default() }, 3);
        for _ in 0..4 {
            m.measure().unwrap();
        }
    }

    #[test]
    fn refused_settings_are_reported() {
        let mut m = meter(SimFaults { fixed_range: true, ..Default::default() }, 4);
        let change = SettingsChange { range: Range::new(2), ..Default::default() };
        assert!(matches!(m.configure(change), Err(Error::SettingsNotApplied { .. })));
    }

    /// Seen on a real meter just after it was switched on: the first request is
    /// lost, then writes time out until the connection is opened again.
    struct SwitchedOn {
        meter: SimTransport,
        writes: u32,
        restarted: bool,
    }

    impl Transport for SwitchedOn {
        fn write(&mut self, report: &Report) -> io::Result<()> {
            self.writes += 1;
            match (self.restarted, self.writes) {
                (true, _) => self.meter.write(report),
                (false, 1) => Ok(()),
                (false, _) => Err(io::ErrorKind::TimedOut.into()),
            }
        }

        fn read(&mut self, timeout: Duration) -> io::Result<Option<Report>> {
            self.meter.read(timeout)
        }

        fn restart(&mut self) -> io::Result<()> {
            self.restarted = true;
            Ok(())
        }
    }

    #[test]
    fn a_meter_that_was_just_switched_on_answers_the_second_request() {
        let start = SwitchedOn { meter: SimTransport::new(7), writes: 0, restarted: false };
        let mut m = Meter::with_timing(
            start,
            Timing { reply_timeout: Duration::from_millis(3), attempts: 2 },
        );
        m.measure().unwrap();
        assert_eq!(m.transport.writes, 2);
    }

    /// Accepts writes only after some time.
    struct SlowStart {
        meter: SimTransport,
        timeouts: u32,
    }

    impl Transport for SlowStart {
        fn write(&mut self, report: &Report) -> io::Result<()> {
            if self.timeouts > 0 {
                self.timeouts -= 1;
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.meter.write(report)
        }

        fn read(&mut self, timeout: Duration) -> io::Result<Option<Report>> {
            self.meter.read(timeout)
        }
    }

    #[test]
    fn write_timeouts_are_retried() {
        let timing = Timing { reply_timeout: Duration::from_millis(3), attempts: 3 };
        let start = |timeouts| {
            Meter::with_timing(SlowStart { meter: SimTransport::new(6), timeouts }, timing)
        };
        start(2).measure().unwrap();
        assert!(matches!(start(3).measure(), Err(Error::Io(_))));
    }

    #[test]
    fn silent_meter_is_an_error() {
        let faults = SimFaults { lost: 1.0, ..Default::default() };
        assert!(matches!(meter(faults, 5).measure(), Err(Error::NoReply(_))));
    }
}
