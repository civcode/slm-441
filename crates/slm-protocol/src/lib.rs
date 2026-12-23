//! Protocol of the SLM-441 USB sound level meter (`64bd:74e3`).
//!
//! This crate only converts between bytes and values. It does no I/O, uses no
//! clock and has no dependencies. See `docs/PROTOCOL.md` for the specification.

pub mod civil;
mod history;

pub use civil::DateTime;
pub use history::{HistoryError, HistoryParser, Sample, Session};

/// USB vendor ID.
pub const VENDOR_ID: u16 = 0x64BD;
/// USB product ID. Other models, such as the GM1356, use the same one.
pub const PRODUCT_ID: u16 = 0x74E3;
/// Length of every report in both directions, without a report ID.
pub const REPORT_LEN: usize = 8;

/// One HID report without a report ID.
pub type Report = [u8; REPORT_LEN];

/// Frequency weighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Weighting {
    A,
    C,
}

impl Weighting {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::C => "C",
        }
    }
}

/// Time weighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Response {
    Fast,
    Slow,
}

impl Response {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Slow => "slow",
        }
    }
}

/// Measuring range code, 0 to 15. Only 0 to 4 have a known meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Range(u8);

impl Range {
    /// 30 to 130 dB.
    pub const FULL: Self = Self(0);

    /// Returns `None` for codes without a known meaning, which must not be sent.
    pub fn new(code: u8) -> Option<Self> {
        (code <= 4).then_some(Self(code))
    }

    pub fn code(self) -> u8 {
        self.0
    }

    /// Lower and upper limit in dB according to the vendor software.
    pub fn limits(self) -> Option<(u8, u8)> {
        match self.0 {
            0 => Some((30, 130)),
            1 => Some((30, 80)),
            2 => Some((50, 100)),
            3 => Some((60, 110)),
            4 => Some((80, 130)),
            _ => None,
        }
    }
}

/// The settings and status byte used in readings, settings and recordings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Flags {
    /// Reported by the meter only; never sent.
    pub low_battery: bool,
    pub response: Response,
    pub max_hold: bool,
    pub weighting: Weighting,
    pub range: Range,
}

impl Flags {
    pub fn from_byte(b: u8) -> Self {
        Self {
            low_battery: b & 0x80 != 0,
            response: if b & 0x40 != 0 { Response::Fast } else { Response::Slow },
            max_hold: b & 0x20 != 0,
            weighting: if b & 0x10 != 0 { Weighting::C } else { Weighting::A },
            range: Range(b & 0x0F),
        }
    }

    /// The byte for a settings command. The battery bit is always clear.
    pub fn to_settings_byte(self) -> u8 {
        let mut b = self.range.0;
        if self.response == Response::Fast {
            b |= 0x40;
        }
        if self.max_hold {
            b |= 0x20;
        }
        if self.weighting == Weighting::C {
            b |= 0x10;
        }
        b
    }

    /// The byte as the meter sends it, including the battery bit.
    pub fn to_byte(self) -> u8 {
        self.to_settings_byte() | if self.low_battery { 0x80 } else { 0 }
    }

    /// Compares everything a settings command can change.
    pub fn same_settings(self, other: Self) -> bool {
        self.to_settings_byte() == other.to_settings_byte()
    }
}

/// Filler byte for the unused part of a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Padding {
    /// `0x00`, used by the vendor app for repeated polls.
    Zero,
    /// `0x23` (`#`), used by the vendor app for everything else.
    Hash,
}

/// A command from the host. These four are the only known ones: do not send
/// other opcodes, since they might erase recordings or change the calibration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Measure(Padding),
    WriteSettings(Flags),
    HistoryBegin,
    HistoryNext(Padding),
}

impl Command {
    pub fn encode(self) -> Report {
        let (opcode, pad) = match self {
            Self::Measure(p) => (0xB3, p),
            Self::WriteSettings(_) => (0x56, Padding::Hash),
            Self::HistoryBegin => (0xB5, Padding::Hash),
            Self::HistoryNext(p) => (0xC4, p),
        };
        let mut r = [if pad == Padding::Zero { 0 } else { 0x23 }; REPORT_LEN];
        r[0] = opcode;
        if let Self::WriteSettings(flags) = self {
            r[1] = flags.to_settings_byte();
        }
        r
    }
}

/// Replies carry no type marker, so each check is only valid for the reply to
/// the matching command.
pub fn is_settings_ack(r: &Report) -> bool {
    r[0] == 0xC4
}

pub fn is_history_ack(r: &Report) -> bool {
    r[0] == 0xEF
}

/// A recording download must start with a session header or the end marker.
pub fn is_history_start(r: &Report) -> bool {
    matches!(r[0], history::HEADER | history::END)
}

/// One live reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    /// Sound level in tenths of a dB.
    pub tenths_db: i16,
    pub flags: Flags,
    /// The complete reply. Bytes 3 to 7 have no known meaning.
    pub raw: Report,
}

impl Reading {
    /// Decodes the reply to [`Command::Measure`]. Returns `None` if it cannot
    /// be a level: 130.0 dB is `05 14`, so the first byte is always small.
    pub fn decode(raw: Report) -> Option<Self> {
        (raw[0] < 0x10).then(|| Self {
            tenths_db: i16::from_be_bytes([raw[0], raw[1]]),
            flags: Flags::from_byte(raw[2]),
            raw,
        })
    }

    pub fn db(&self) -> f64 {
        f64::from(self.tenths_db) / 10.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(response: Response, max_hold: bool, weighting: Weighting, range: u8) -> Flags {
        Flags { low_battery: false, response, max_hold, weighting, range: Range(range) }
    }

    #[test]
    fn live_replies_from_the_spec() {
        let r = Reading::decode([0x02, 0x02, 0x40, 1, 2, 3, 4, 5]).unwrap();
        assert_eq!((r.tenths_db, r.flags), (514, flags(Response::Fast, false, Weighting::A, 0)));
        let r = Reading::decode([0x03, 0xAC, 0x10, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!((r.tenths_db, r.flags), (940, flags(Response::Slow, false, Weighting::C, 0)));
        let r = Reading::decode([0x05, 0x14, 0xE4, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(r.tenths_db, 1300);
        assert!(r.flags.low_battery && r.flags.max_hold);
        // captured from a real GM1356 by the dobra-noc/gm1356 project
        let r = Reading::decode([0x02, 0x92, 0x74, 0x9B, 0x90, 0xDD, 0xC0, 0xFF]).unwrap();
        assert_eq!((r.tenths_db, r.flags), (658, flags(Response::Fast, true, Weighting::C, 4)));
    }

    #[test]
    fn acknowledgements_are_not_levels() {
        assert_eq!(Reading::decode([0xC4, 0, 0, 0, 0, 0, 0, 0]), None);
        assert_eq!(Reading::decode([0xEF, 0, 0, 0, 0, 0, 0, 0]), None);
    }

    #[test]
    fn commands_match_the_vendor_app() {
        let enc = |c: Command| c.encode();
        assert_eq!(enc(Command::Measure(Padding::Zero)), [0xB3, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(enc(Command::HistoryBegin), [0xB5, 35, 35, 35, 35, 35, 35, 35]);
        assert_eq!(enc(Command::HistoryNext(Padding::Hash)), [0xC4, 35, 35, 35, 35, 35, 35, 35]);
        let set = |f| enc(Command::WriteSettings(f));
        assert_eq!(set(flags(Response::Fast, false, Weighting::A, 0))[..3], [0x56, 0x40, 0x23]);
        assert_eq!(set(flags(Response::Slow, false, Weighting::C, 4))[..3], [0x56, 0x14, 0x23]);
        assert_eq!(set(flags(Response::Fast, true, Weighting::A, 0))[..3], [0x56, 0x60, 0x23]);
    }

    #[test]
    fn flags_round_trip_without_the_battery_bit() {
        for b in 0..=255u8 {
            assert_eq!(Flags::from_byte(b).to_settings_byte(), b & 0x7F);
            assert_eq!(Flags::from_byte(b).to_byte(), b);
        }
    }

    #[test]
    fn undefined_ranges_cannot_be_created() {
        assert!(Range::new(4).is_some());
        assert!(Range::new(5).is_none());
        assert_eq!(Flags::from_byte(0x07).range.limits(), None);
    }
}
