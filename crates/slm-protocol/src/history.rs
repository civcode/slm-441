//! Recordings stored in the meter.

use std::fmt;

use crate::{DateTime, Flags, Report};

pub(crate) const HEADER: u8 = 0xFD;
pub(crate) const END: u8 = 0xFF;
const HEADER_LEN: usize = 9;
const PAIR_LEN: usize = 3;
/// Unused half of a sample pair.
const FILLER: u16 = 0xFFF;
/// 140 dB. The meter ends at 130 dB, so anything above means lost data.
const MAX_RAW: u16 = 2800;

/// A stored level in units of 0.05 dB. Live readings use 0.1 dB instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Sample(pub u16);

impl Sample {
    pub fn db(self) -> f64 {
        f64::from(self.0) / 20.0
    }
}

/// One recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub flags: Flags,
    /// Start according to the meter's clock, `None` if the clock was not set.
    pub start: Option<DateTime>,
    pub interval_s: u8,
    pub samples: Vec<Sample>,
}

impl Session {
    fn from_header(h: &[u8]) -> Self {
        let bcd = |b: u8| (b >> 4) * 10 + (b & 0x0F);
        Self {
            flags: Flags::from_byte(h[1]),
            start: DateTime::new(
                2000 + i32::from(bcd(h[7])),
                bcd(h[6]),
                bcd(h[5]),
                bcd(h[4]),
                bcd(h[3]),
                bcd(h[2]),
            ),
            interval_s: h[8],
            samples: Vec::new(),
        }
    }

    /// Time of the sample with the given index.
    pub fn time_of(&self, index: usize) -> Option<DateTime> {
        let offset = index as i64 * i64::from(self.interval_s);
        self.start.map(|s| s.plus_seconds(offset))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryError {
    /// The data does not begin with a session header.
    MissingHeader,
    /// An impossible level: part of the data was lost.
    OutOfSync,
}

impl fmt::Display for HistoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::MissingHeader => "recording data does not start with a header",
            Self::OutOfSync => "recording data is damaged, part of it was probably lost",
        })
    }
}

impl std::error::Error for HistoryError {}

/// Parses a download report by report. Records are not aligned to reports.
#[derive(Debug, Default)]
pub struct HistoryParser {
    buf: Vec<u8>,
    sessions: Vec<Session>,
    done: bool,
}

impl HistoryParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// True once the end marker was found.
    pub fn is_done(&self) -> bool {
        self.done
    }

    pub fn sessions(&self) -> &[Session] {
        &self.sessions
    }

    pub fn into_sessions(self) -> Vec<Session> {
        self.sessions
    }

    pub fn feed(&mut self, report: &Report) -> Result<(), HistoryError> {
        self.buf.extend_from_slice(report);
        let mut pos = 0;
        while !self.done {
            let rest = &self.buf[pos..];
            match rest.first() {
                None => break,
                Some(&END) => self.done = true,
                Some(&HEADER) => {
                    let Some(h) = rest.get(..HEADER_LEN) else { break };
                    self.sessions.push(Session::from_header(h));
                    pos += HEADER_LEN;
                }
                Some(_) => {
                    let Some(&[a, b, c]) = rest.first_chunk::<PAIR_LEN>() else { break };
                    let session = self.sessions.last_mut().ok_or(HistoryError::MissingHeader)?;
                    let first = u16::from(a) << 4 | u16::from(b) >> 4;
                    let second = u16::from(b & 0x0F) << 8 | u16::from(c);
                    for raw in [first, second] {
                        match raw {
                            FILLER => {}
                            0..=MAX_RAW => session.samples.push(Sample(raw)),
                            _ => return Err(HistoryError::OutOfSync),
                        }
                    }
                    pos += PAIR_LEN;
                }
            }
        }
        self.buf.drain(..pos);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Response, Weighting};

    fn parse(reports: &[Report]) -> Result<HistoryParser, HistoryError> {
        let mut p = HistoryParser::new();
        for r in reports {
            p.feed(r)?;
        }
        Ok(p)
    }

    fn rows(s: &Session) -> Vec<String> {
        let row = |(i, x): (usize, &Sample)| format!("{} {:.2}", s.time_of(i).unwrap(), x.db());
        s.samples.iter().enumerate().map(row).collect()
    }

    #[test]
    fn worked_example_from_the_spec() {
        let p = parse(&[
            [0xFD, 0x40, 0x28, 0x53, 0x08, 0x30, 0x11, 0x23],
            [0x01, 0x45, 0x63, 0x2E, 0x3F, 0xC6, 0x04, 0xFF],
        ])
        .unwrap();
        assert!(p.is_done());
        assert_eq!(
            rows(&p.sessions()[0]),
            [
                "2023-11-30T08:53:28 55.50",
                "2023-11-30T08:53:29 40.70",
                "2023-11-30T08:53:30 51.00",
                "2023-11-30T08:53:31 77.00",
            ]
        );
    }

    #[test]
    fn two_unaligned_sessions_from_the_spec() {
        let p = parse(&[
            [0xFD, 0x40, 0x00, 0x00, 0x12, 0x01, 0x06, 0x25],
            [0x05, 0x4B, 0x04, 0xBA, 0xFD, 0x10, 0x30, 0x15],
            [0x12, 0x01, 0x06, 0x25, 0x0A, 0x75, 0x87, 0x54],
            [0xFF; 8],
        ])
        .unwrap();
        assert!(p.is_done());
        let s = p.sessions();
        assert_eq!(rows(&s[0]), ["2025-06-01T12:00:00 60.00", "2025-06-01T12:00:05 60.50"]);
        assert_eq!(rows(&s[1]), ["2025-06-01T12:15:30 94.00", "2025-06-01T12:15:40 93.80"]);
        assert_eq!((s[0].flags.response, s[0].flags.weighting), (Response::Fast, Weighting::A));
        assert_eq!((s[1].flags.response, s[1].flags.weighting), (Response::Slow, Weighting::C));
    }

    #[test]
    fn empty_memory() {
        let p = parse(&[[0xFF; 8]]).unwrap();
        assert!(p.is_done() && p.sessions().is_empty());
    }

    #[test]
    fn low_byte_ff_is_data_not_the_end() {
        // 63.95 dB is 0x4FF; the vendor app would stop here
        let p = parse(&[
            [0xFD, 0x40, 0x00, 0x00, 0x12, 0x01, 0x06, 0x25],
            [0x05, 0x4B, 0x04, 0xFF, 0x4B, 0x04, 0xBA, 0xFF],
        ])
        .unwrap();
        assert!(p.is_done());
        assert_eq!(p.sessions()[0].samples.len(), 4);
        assert_eq!(p.sessions()[0].samples[1].db(), 63.95);
    }

    #[test]
    fn filler_and_unset_clock() {
        let p = parse(&[[0xFD, 0x40, 0, 0, 0, 0, 0, 0], [0x01, 0x4B, 0x0F, 0xFF, 0xFF, 0, 0, 0]])
            .unwrap();
        let s = &p.sessions()[0];
        assert!(p.is_done());
        assert_eq!(s.start, None);
        assert_eq!(s.samples, [Sample(0x4B0)]);
    }

    #[test]
    fn damaged_data_is_reported() {
        assert_eq!(parse(&[[0x4B; 8]]).unwrap_err(), HistoryError::MissingHeader);
        let bad = [[0xFD, 0x40, 0, 0, 0x12, 1, 6, 0x25], [0x05, 0xB5, 0x63, 0x2E, 0, 0, 0, 0]];
        assert_eq!(parse(&bad).unwrap_err(), HistoryError::OutOfSync);
    }
}
