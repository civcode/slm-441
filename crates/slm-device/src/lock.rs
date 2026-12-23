use std::fs::File;
use std::path::PathBuf;

/// Keeps two programs from using the same meter, which would mix up their
/// replies. The operating system releases the lock when the program ends.
///
/// The lock is a separate file: opening the device itself a second time would
/// keep the connection alive that [`crate::Transport::restart`] has to close.
pub(crate) struct DeviceLock {
    /// `None` if locking is not possible on this computer.
    _file: Option<File>,
}

impl DeviceLock {
    /// Returns `None` if another program holds the lock.
    pub fn acquire(device: &str) -> Option<Self> {
        let name: String =
            device.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let path: PathBuf = std::env::temp_dir().join(format!("slm-441{name}.lock"));
        // the file may belong to another user, and reading is enough for a lock
        let file = File::open(&path).or_else(|_| {
            File::options().read(true).write(true).create(true).truncate(false).open(&path)
        });
        match file {
            Ok(file) => file.try_lock().is_ok().then_some(Self { _file: Some(file) }),
            // an unusable temporary folder must not make the meter unusable
            Err(_) => Some(Self { _file: None }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_holder_at_a_time() {
        let device = format!("/test/{}", std::process::id());
        let first = DeviceLock::acquire(&device).unwrap();
        assert!(DeviceLock::acquire(&device).is_none());
        assert!(DeviceLock::acquire(&format!("{device}-other")).is_some());
        drop(first);
        assert!(DeviceLock::acquire(&device).is_some());
    }
}
