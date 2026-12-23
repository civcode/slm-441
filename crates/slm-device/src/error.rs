use std::{fmt, io};

use slm_protocol::{Flags, HistoryError};

#[derive(Debug)]
pub enum Error {
    /// No matching USB device is connected.
    NotFound,
    /// Another program on this computer is using the meter.
    Busy,
    /// The meter is connected but could not be opened.
    Open {
        path: String,
        message: String,
    },
    /// Reading or writing failed, usually because the meter was unplugged.
    Io(io::Error),
    /// The meter did not send a valid reply.
    NoReply(&'static str),
    History(HistoryError),
    /// The meter accepted new settings but reports different ones.
    SettingsNotApplied {
        wanted: Flags,
        actual: Flags,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str(
                "no sound level meter found (USB ID 64bd:74e3). Is it switched on and connected?",
            ),
            Self::Busy => f.write_str("the meter is in use by another slm program"),
            Self::Open { path, message } => {
                write!(f, "cannot open the meter at {path}: {message}")?;
                if cfg!(target_os = "linux") {
                    f.write_str(
                        "\nIf this is a permission problem, install the udev rule from \
                         packaging/linux (see README) and reconnect the meter.",
                    )?;
                }
                Ok(())
            }
            Self::Io(e) => write!(f, "connection to the meter lost: {e}"),
            Self::NoReply(what) => write!(f, "the meter did not answer ({what})"),
            Self::History(e) => write!(f, "{e}. Please try again"),
            Self::SettingsNotApplied { .. } => {
                f.write_str("the meter confirmed the new settings but did not apply all of them")
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<HistoryError> for Error {
    fn from(e: HistoryError) -> Self {
        Self::History(e)
    }
}
