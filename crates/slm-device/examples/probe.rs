//! Measures how a real meter behaves, to answer the open questions in
//! `docs/PROTOCOL.md`, section 11.
//!
//!     cargo run --release -p slm-device --example probe -- OUT_DIR [--sim] [--device PATH]
//!
//! Writes `probe-summary.txt` (also printed) and `probe-raw.csv` to OUT_DIR.
//! Sends only the four known commands and restores the settings at the end.
//! Takes about one minute, plus the download time of stored recordings.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::error::Error;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use slm_device::protocol::{
    Command, Flags, HistoryParser, Padding, Range, Reading, Report, Response, is_history_ack,
    is_settings_ack,
};
use slm_device::{Direction, HidTransport, SimTransport, TraceTransport, Transport};

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

const TIMEOUT: Duration = Duration::from_millis(400);

struct Probe {
    transport: Box<dyn Transport>,
    text: String,
}

impl Probe {
    fn say(&mut self, line: impl AsRef<str>) {
        println!("{}", line.as_ref());
        let _ = writeln!(self.text, "{}", line.as_ref());
    }

    fn drain(&mut self) -> Result {
        for _ in 0..64 {
            if self.transport.read(Duration::from_millis(1))?.is_none() {
                break;
            }
        }
        Ok(())
    }

    /// One request without retries, so that missing replies become visible.
    fn once(&mut self, command: Command) -> Result<Option<(Report, Duration)>> {
        let start = Instant::now();
        self.transport.write(&command.encode())?;
        Ok(self.transport.read(TIMEOUT)?.map(|r| (r, start.elapsed())))
    }

    fn reading(&mut self) -> Result<Reading> {
        for _ in 0..5 {
            self.drain()?;
            if let Some((r, _)) = self.once(Command::Measure(Padding::Zero))?
                && let Some(reading) = Reading::decode(r)
            {
                return Ok(reading);
            }
        }
        Err("no reading after 5 attempts".into())
    }

    /// Writes settings and returns the acknowledgement and what is read back.
    fn set(&mut self, flags: Flags) -> Result<(Option<Report>, Flags)> {
        self.drain()?;
        let ack = self.once(Command::WriteSettings(flags))?.map(|(r, _)| r);
        Ok((ack, self.reading()?.flags))
    }

    fn replies_and_latency(&mut self) -> Result {
        self.say("\n== 1. Replies to identical requests, back to back");
        for padding in [Padding::Zero, Padding::Hash] {
            self.drain()?;
            let mut times = Vec::new();
            let (mut missing, mut invalid) = (0, 0);
            for _ in 0..200 {
                match self.once(Command::Measure(padding))? {
                    Some((r, t)) => {
                        times.push(t);
                        invalid += u32::from(Reading::decode(r).is_none());
                    }
                    None => missing += 1,
                }
            }
            times.sort();
            let at = |q: usize| times.get(times.len() * q / 100).map_or(0.0, |t| ms(*t));
            let max = times.last().map_or(0.0, |t| ms(*t));
            self.say(format!(
                "padding {padding:?}: 200 requests, {missing} without reply, {invalid} invalid; \
                 round trip ms: min {:.1} median {:.1} p95 {:.1} max {max:.1}",
                at(0),
                at(50),
                at(95)
            ));
        }
        Ok(())
    }

    fn update_rate(&mut self, original: Flags) -> Result {
        self.say("\n== 2. How often the level changes, and bytes 3 to 7 of the reply");
        for response in [Response::Fast, Response::Slow] {
            self.set(Flags { response, ..original })?;
            let start = Instant::now();
            let mut last: Option<(i16, Instant)> = None;
            let mut gaps = Vec::new();
            let mut seen: [BTreeSet<u8>; 5] = Default::default();
            let mut polls = 0;
            while start.elapsed() < Duration::from_secs(12) {
                // limits the log size with the simulated meter, which answers at once
                std::thread::sleep(Duration::from_millis(2));
                let Some((r, _)) = self.once(Command::Measure(Padding::Zero))? else { continue };
                let Some(reading) = Reading::decode(r) else { continue };
                polls += 1;
                for (set, byte) in seen.iter_mut().zip(&r[3..]) {
                    set.insert(*byte);
                }
                let now = Instant::now();
                match last {
                    Some((level, _)) if level == reading.tenths_db => {}
                    _ => {
                        if let Some((_, t)) = last {
                            gaps.push(now - t);
                        }
                        last = Some((reading.tenths_db, now));
                    }
                }
            }
            gaps.sort();
            let median = gaps.get(gaps.len() / 2).map_or(0.0, |t| ms(*t));
            self.say(format!(
                "{response:?}: {polls} polls in 12 s, level changed {} times, \
                 median time between changes {median:.0} ms",
                gaps.len()
            ));
            for (i, set) in seen.iter().enumerate() {
                let sample: Vec<_> = set.iter().take(8).map(|b| format!("{b:02X}")).collect();
                self.say(format!(
                    "  byte {}: {} different values: {}",
                    i + 3,
                    set.len(),
                    sample.join(" ")
                ));
            }
        }
        Ok(())
    }

    fn settings(&mut self, original: Flags) -> Result {
        self.say("\n== 3. Ranges and MAX hold");
        for code in 0..=4 {
            let range = Range::new(code).expect("known code");
            let wanted = Flags { range, max_hold: false, ..original };
            let (ack, actual) = self.set(wanted)?;
            self.say(format!(
                "range {code}: ack {}, applied: {}, meter reports range {}",
                ack.map_or("none".into(), hex),
                yes(ack.is_some_and(|r| is_settings_ack(&r)) && actual.same_settings(wanted)),
                actual.range.code()
            ));
        }
        let wanted = Flags { range: Range::FULL, max_hold: true, ..original };
        let (ack, actual) = self.set(wanted)?;
        let mut levels = Vec::new();
        for _ in 0..20 {
            levels.push(self.reading()?.db());
            std::thread::sleep(Duration::from_millis(250));
        }
        self.say(format!(
            "MAX hold: ack {}, applied: {}, level never falls: {}",
            ack.map_or("none".into(), hex),
            yes(actual.same_settings(wanted)),
            yes(levels.is_sorted())
        ));
        self.say(format!("  levels over 5 s: {levels:?}"));
        Ok(())
    }

    fn history(&mut self) -> Result {
        self.say("\n== 4. Download of recordings");
        self.drain()?;
        let Some((ack, t)) = self.once(Command::HistoryBegin)? else {
            self.say("no reply to B5");
            return Ok(());
        };
        self.say(format!(
            "reply to B5: {} after {:.1} ms, valid: {}",
            hex(ack),
            ms(t),
            yes(is_history_ack(&ack))
        ));
        let mut parser = HistoryParser::new();
        let mut times = Vec::new();
        let mut last = ack;
        while !parser.is_done() {
            let padding = if times.is_empty() { Padding::Hash } else { Padding::Zero };
            let Some((r, t)) = self.once(Command::HistoryNext(padding))? else {
                self.say(format!("no reply to block {}", times.len() + 1));
                break;
            };
            if times.is_empty() {
                self.say(format!("first block: {}", hex(r)));
            }
            parser.feed(&r)?;
            times.push(t);
            last = r;
        }
        self.say(format!("last block:  {}", hex(last)));
        let total: Duration = times.iter().sum();
        self.say(format!(
            "{} blocks in {:.2} s, {:.1} ms per block",
            times.len(),
            total.as_secs_f64(),
            ms(total) / times.len().max(1) as f64
        ));
        for s in parser.sessions() {
            let start = s.start.map_or("unknown".into(), |t| t.to_string());
            let odd = s.samples.iter().filter(|x| x.0 % 2 == 1).count();
            self.say(format!(
                "  start {start}, every {} s, {} samples, {odd} not a multiple of 0.1 dB",
                s.interval_s,
                s.samples.len()
            ));
        }
        Ok(())
    }
}

fn ms(t: Duration) -> f64 {
    t.as_secs_f64() * 1000.0
}

fn yes(v: bool) -> &'static str {
    if v { "yes" } else { "NO" }
}

fn hex(r: Report) -> String {
    r.map(|b| format!("{b:02X}")).join(" ")
}

fn main() -> Result {
    let (mut dir, mut path, mut sim) = (None, None, false);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--sim" => sim = true,
            "--device" => path = args.next(),
            _ if dir.is_none() && !a.starts_with('-') => dir = Some(a),
            _ => return Err(format!("unexpected argument {a}").into()),
        }
    }
    let dir = dir.ok_or("usage: probe OUT_DIR [--sim] [--device PATH]")?;
    let dir = Path::new(&dir);
    fs::create_dir_all(dir)?;

    let inner: Box<dyn Transport> = if sim {
        Box::new(SimTransport::new(1))
    } else {
        Box::new(HidTransport::open(path.as_deref())?)
    };
    let raw = Rc::new(RefCell::new(String::from("seconds,direction,bytes\n")));
    let (log, start) = (raw.clone(), Instant::now());
    let transport = TraceTransport::new(inner, move |direction, r: &Report| {
        let d = if direction == Direction::ToMeter { "to" } else { "from" };
        let _ = writeln!(log.borrow_mut(), "{:.4},{d},{}", start.elapsed().as_secs_f64(), hex(*r));
    });
    let mut probe = Probe { transport: Box::new(transport), text: String::new() };

    let result = (|| {
        let original = probe.reading()?.flags;
        probe.say(format!("settings at the start: {original:?}"));
        let result = (|| {
            probe.replies_and_latency()?;
            probe.update_rate(original)?;
            probe.settings(original)
        })();
        let restored = probe.set(original)?.1.same_settings(original);
        probe.say(format!("\nsettings restored: {}", yes(restored)));
        result?;
        probe.history()
    })();
    if let Err(e) = &result {
        probe.say(format!("\nstopped: {e}"));
    }
    fs::write(dir.join("probe-summary.txt"), &probe.text)?;
    fs::write(dir.join("probe-raw.csv"), raw.borrow().as_str())?;
    result
}
