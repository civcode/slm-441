use std::ffi::CString;
use std::io;
use std::time::Duration;

use hidapi::{HidApi, HidDevice};
use slm_protocol::{PRODUCT_ID, REPORT_LEN, Report, VENDOR_ID};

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
    api.device_list()
        .filter(|d| d.vendor_id() == VENDOR_ID && d.product_id() == PRODUCT_ID)
        .map(|d| DeviceInfo {
            path: d.path().to_string_lossy().into_owned(),
            manufacturer: text(d.manufacturer_string()),
            product: text(d.product_string()),
            serial: text(d.serial_number()),
        })
        .collect()
}

/// Lists all connected meters.
pub fn list_devices() -> Result<Vec<DeviceInfo>, Error> {
    Ok(infos(&api()?))
}

/// A real meter connected over USB.
pub struct HidTransport {
    device: HidDevice,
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
        let device = api
            .open_path(&c_path)
            .map_err(|e| Error::Open { path: info.path, message: e.to_string() })?;
        Ok(Self { device })
    }
}

impl Transport for HidTransport {
    fn write(&mut self, report: &Report) -> io::Result<()> {
        // HIDAPI expects a leading report ID, 0 meaning "none"
        let mut buf = [0; REPORT_LEN + 1];
        buf[1..].copy_from_slice(report);
        self.device.write(&buf).map(drop).map_err(io::Error::other)
    }

    fn read(&mut self, timeout: Duration) -> io::Result<Option<Report>> {
        let ms = timeout.as_millis().clamp(1, 60_000) as i32;
        // larger than a report, so that an unexpected length is noticed
        let mut buf = [0; 64];
        match self.device.read_timeout(&mut buf, ms).map_err(io::Error::other)? {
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
