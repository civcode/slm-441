//! Measures continuously, stores the readings and tells everyone interested.
//!
//! [`Hub`] owns the meter: one thread uses it, all others send requests to
//! that thread and receive events.

mod hub;
mod store;

pub use hub::{AnyMeter, Config, Hub, Opener, Status};
pub use store::{Bucket, Error as StoreError, LogEntry, RETENTION_DAYS, Store};

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since 1970-01-01 UTC.
pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}
