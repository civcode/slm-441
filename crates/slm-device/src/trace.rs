use std::io;
use std::time::Duration;

use slm_protocol::Report;

use crate::Transport;

/// Passes every report to a function before handing it on, for debugging.
pub struct TraceTransport<T, F> {
    inner: T,
    log: F,
}

/// Direction of a traced report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    ToMeter,
    FromMeter,
}

impl<T: Transport, F: FnMut(Direction, &Report)> TraceTransport<T, F> {
    pub fn new(inner: T, log: F) -> Self {
        Self { inner, log }
    }
}

impl<T: Transport, F: FnMut(Direction, &Report)> Transport for TraceTransport<T, F> {
    fn write(&mut self, report: &Report) -> io::Result<()> {
        (self.log)(Direction::ToMeter, report);
        self.inner.write(report)
    }

    fn read(&mut self, timeout: Duration) -> io::Result<Option<Report>> {
        let reply = self.inner.read(timeout)?;
        if let Some(report) = &reply {
            (self.log)(Direction::FromMeter, report);
        }
        Ok(reply)
    }

    fn restart(&mut self) -> io::Result<()> {
        self.inner.restart()
    }
}
