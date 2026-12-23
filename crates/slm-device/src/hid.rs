use std::collections::HashSet;
use std::ffi::CString;
use std::io;
use std::time::Duration;

use hidapi::{HidApi, HidDevice, HidError};
use slm_protocol::{PRODUCT_ID, REPORT_LEN, Report, VENDOR_ID};

use crate::lock::DeviceLock;
use crate::{Error, Transport};

/// A connected device with the USB ID of the meter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Platform-specific path, for example `/dev/hidraw3`.
    pub path: String,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
    pub serial: Option<String>,
}

fn api() -> Result<HidApi, Error> {
    HidApi::new().map_err(|e| Error::Io(io::Error::other(e)))
}

fn infos(api: &HidApi) -> Vec<DeviceInfo> {
    let text = |s: Option<&str>| s.filter(|s| !s.is_empty()).map(str::to_owned);
    let entries = api
        .device_list()
        .filter(|d| d.vendor_id() == VENDOR_ID && d.product_id() == PRODUCT_ID)
        .map(|d| DeviceInfo {
            path: d.path().to_string_lossy().into_owned(),
            manufacturer: text(d.manufacturer_string()),
            product: text(d.product_string()),
            serial: text(d.serial_number()),
        })
        .collect();
    unique(entries)
}

/// HIDAPI returns one entry per usage in the report descriptor, and the
/// SLM-441 has two of them on the same path.
fn unique(mut entries: Vec<DeviceInfo>) -> Vec<DeviceInfo> {
    let mut seen = HashSet::new();
    entries.retain(|d| seen.insert(d.path.clone()));
    entries
}

/// Lists all connected meters.
pub fn list_devices() -> Result<Vec<DeviceInfo>, Error> {
    Ok(infos(&api()?))
}

/// A real meter connected over USB.
pub struct HidTransport {
    path: CString,
    /// `None` only if reopening failed.
    device: Option<HidDevice>,
    /// Released when this object is dropped.
    _lock: DeviceLock,
}

impl HidTransport {
    /// Opens the meter at `path`, or the first one found.
    pub fn open(path: Option<&str>) -> Result<Self, Error> {
        let api = api()?;
        let found = infos(&api);
        let info = match path {
            Some(p) => found.into_iter().find(|d| d.path == p),
            None => found.into_iter().next(),
        }
        .ok_or(Error::NotFound)?;
        let c_path = CString::new(info.path.as_str()).map_err(|_| Error::NotFound)?;
        let lock = DeviceLock::acquire(&info.path).ok_or(Error::Busy)?;
        let device = api
            .open_path(&c_path)
            .map_err(|e| Error::Open { path: info.path, message: e.to_string() })?;
        Ok(Self { path: c_path, device: Some(device), _lock: lock })
    }
}

impl HidTransport {
    fn device(&self) -> io::Result<&HidDevice> {
        self.device.as_ref().ok_or_else(|| io::ErrorKind::NotConnected.into())
    }
}

impl Transport for HidTransport {
    fn write(&mut self, report: &Report) -> io::Result<()> {
        // HIDAPI expects a leading report ID, 0 meaning "none"
        let mut buf = [0; REPORT_LEN + 1];
        buf[1..].copy_from_slice(report);
        self.device()?.write(&buf).map(drop).map_err(|e| match e {
            // keep the error kind, so that a timeout can be retried
            HidError::IoError { error } => error,
            e => io::Error::other(e),
        })
    }

    fn restart(&mut self) -> io::Result<()> {
        // close first: the point is to restart the connection
        self.device = None;
        let api = HidApi::new().map_err(io::Error::other)?;
        self.device = Some(api.open_path(&self.path).map_err(io::Error::other)?);
        Ok(())
    }

    fn read(&mut self, timeout: Duration) -> io::Result<Option<Report>> {
        let ms = timeout.as_millis().clamp(1, 60_000) as i32;
        // larger than a report, so that an unexpected length is noticed
        let mut buf = [0; 64];
        match self.device()?.read_timeout(&mut buf, ms).map_err(io::Error::other)? {
            0 => Ok(None),
            n => buf[..n].try_into().map(Some).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("unexpected report length: {n} bytes instead of {REPORT_LEN}"),
                )
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_meter_is_listed_once() {
        let info = |path: &str| DeviceInfo {
            path: path.into(),
            manufacturer: None,
            product: None,
            serial: None,
        };
        let found = unique(vec![info("/dev/hidraw3"), info("/dev/hidraw3"), info("/dev/hidraw5")]);
        assert_eq!(found, [info("/dev/hidraw3"), info("/dev/hidraw5")]);
    }
}
