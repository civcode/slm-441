//! Access to the SLM-441 sound level meter.
//!
//! [`Meter`] implements requests, replies and retries on top of a
//! [`Transport`]: [`HidTransport`] for real hardware or [`SimTransport`] for
//! a simulated meter. Only one program should talk to a meter at a time,
//! because replies do not say which request they belong to.

mod error;
mod hid;
mod lock;
mod meter;
mod sim;
mod trace;

use std::io;
use std::time::Duration;

pub use error::Error;
pub use hid::{DeviceInfo, HidTransport, list_devices};
pub use meter::{Meter, SettingsChange, Timing};
pub use sim::{SimFaults, SimTransport};
pub use slm_protocol as protocol;
pub use trace::{Direction, TraceTransport};

use slm_protocol::Report;

/// Sends and receives single reports.
pub trait Transport {
    fn write(&mut self, report: &Report) -> io::Result<()>;
    /// Waits for a report. Returns `None` if none arrives in time.
    fn read(&mut self, timeout: Duration) -> io::Result<Option<Report>>;
    /// Restarts the connection after a request without a reply.
    fn restart(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<T: Transport + ?Sized> Transport for Box<T> {
    fn write(&mut self, report: &Report) -> io::Result<()> {
        (**self).write(report)
    }

    fn read(&mut self, timeout: Duration) -> io::Result<Option<Report>> {
        (**self).read(timeout)
    }

    fn restart(&mut self) -> io::Result<()> {
        (**self).restart()
    }
}
