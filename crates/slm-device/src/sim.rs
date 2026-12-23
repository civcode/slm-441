//! A simulated meter. It follows the protocol specification, not observations
//! of real hardware, so it cannot prove that the specification is right.

use std::collections::VecDeque;
use std::io;
use std::time::Duration;

use slm_protocol::{DateTime, Flags, Range, Report, Sample, Session};

use crate::Transport;

/// Problems the simulated meter can have.
#[derive(Debug, Clone, Copy, Default)]
pub struct SimFaults {
    /// Probability that a reply never arrives. Does not affect recording data.
    pub lost: f64,
    /// Probability that a reply arrives only after the next request.
    pub late: f64,
    /// Does not answer a level request that is identical to the previous one.
    pub ignore_repeated: bool,
    /// Confirms a new measuring range but does not use it.
    pub fixed_range: bool,
}

/// A simulated meter with changing levels and three recordings.
pub struct SimTransport {
    random: u64,
    faults: SimFaults,
    flags: Flags,
    ambient: f64,
    recordings: Vec<Session>,
    memory: Vec<u8>,
    position: usize,
    ready: VecDeque<Report>,
    late: VecDeque<Report>,
    sent: Vec<Report>,
    last_measure: Option<Report>,
}

impl SimTransport {
    pub fn new(seed: u64) -> Self {
        let mut sim = Self {
            random: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            faults: SimFaults::default(),
            flags: Flags::from_byte(0x40),
            ambient: 42.0,
            recordings: Vec::new(),
            memory: Vec::new(),
            position: 0,
            ready: VecDeque::new(),
            late: VecDeque::new(),
            sent: Vec::new(),
            last_measure: None,
        };
        for (day, flags, interval_s, count) in [(1, 0x40, 1, 60), (2, 0x10, 10, 24), (3, 0, 60, 10)]
        {
            let samples = (0..count).map(|_| Sample((sim.next_tenths() * 2) as u16)).collect();
            sim.recordings.push(Session {
                flags: Flags::from_byte(flags),
                start: DateTime::new(2026, 1, day, 8, 30, 0),
                interval_s,
                samples,
            });
        }
        sim.memory = encode(&sim.recordings);
        sim
    }

    pub fn with_faults(mut self, faults: SimFaults) -> Self {
        self.faults = faults;
        self
    }

    /// The recordings stored in the simulated meter.
    pub fn recordings(&self) -> &[Session] {
        &self.recordings
    }

    /// The most recent requests, oldest first.
    pub fn sent(&self) -> &[Report] {
        &self.sent
    }

    /// Uniform in 0..1 (xorshift).
    fn next_random(&mut self) -> f64 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        (self.random >> 11) as f64 / (1u64 << 53) as f64
    }

    /// A plausible room level with an occasional louder event.
    fn next_tenths(&mut self) -> i16 {
        self.ambient += (42.0 - self.ambient) * 0.1 + (self.next_random() - 0.5) * 2.0;
        let peak = if self.next_random() < 0.03 { 15.0 } else { 0.0 };
        ((self.ambient + peak).clamp(30.0, 130.0) * 10.0).round() as i16
    }
}

impl Transport for SimTransport {
    fn write(&mut self, report: &Report) -> io::Result<()> {
        if self.sent.len() >= 1024 {
            self.sent.clear();
        }
        self.sent.push(*report);
        self.ready.append(&mut self.late);
        let mut reply = [0; 8];
        match report[0] {
            0xB3 => {
                let repeated = self.last_measure.replace(*report) == Some(*report);
                if repeated && self.faults.ignore_repeated {
                    return Ok(());
                }
                reply[..2].copy_from_slice(&self.next_tenths().to_be_bytes());
                reply[2] = self.flags.to_settings_byte();
                reply[7] = 0xFF; // these bytes can hold anything
            }
            0x56 => {
                self.flags = Flags::from_byte(report[1]);
                if self.faults.fixed_range {
                    self.flags.range = Range::FULL;
                }
                reply[0] = 0xC4;
            }
            0xB5 => {
                self.position = 0;
                reply[0] = 0xEF;
            }
            0xC4 => {
                let end = (self.position + 8).min(self.memory.len());
                let block = &self.memory[self.position..end];
                reply = [0xFF; 8];
                reply[..block.len()].copy_from_slice(block);
                self.position = end;
            }
            _ => return Ok(()),
        }
        if report[0] != 0xC4 && self.next_random() < self.faults.lost {
            return Ok(());
        }
        if self.next_random() < self.faults.late {
            self.late.push_back(reply);
        } else {
            self.ready.push_back(reply);
        }
        Ok(())
    }

    fn read(&mut self, timeout: Duration) -> io::Result<Option<Report>> {
        let reply = self.ready.pop_front();
        if reply.is_none() {
            std::thread::sleep(timeout);
        }
        Ok(reply)
    }
}

/// The reverse of `HistoryParser`.
fn encode(sessions: &[Session]) -> Vec<u8> {
    let bcd = |v: u8| ((v / 10) << 4) | (v % 10);
    let mut out = Vec::new();
    for s in sessions {
        let t = s.start.expect("simulated recordings have a start time");
        out.extend([0xFD, s.flags.to_settings_byte()]);
        out.extend([t.second, t.minute, t.hour, t.day, t.month].map(bcd));
        out.extend([bcd((t.year - 2000) as u8), s.interval_s]);
        for pair in s.samples.chunks(2) {
            let (a, b) = (pair[0].0, pair.get(1).map_or(0xFFF, |x| x.0));
            out.extend([(a >> 4) as u8, ((a & 15) << 4 | b >> 8) as u8, b as u8]);
        }
    }
    out.push(0xFF);
    out
}
