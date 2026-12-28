//! Product diagnostics use the selected system log and the existing link owner.
use std::io;
use std::time::{Duration, Instant};

pub(super) type Logs = telemetry::logs::SystemLogs<logging::SystemLogReader>;

pub(super) fn open_logs() -> io::Result<Logs> {
    let source = match logging::open_system_log() {
        Ok(reader) => Some(reader),
        Err(error) if error.kind() == io::ErrorKind::Unsupported => None,
        Err(error) => return Err(error),
    };
    Logs::new(source, Instant::now(), Duration::from_millis(100))
}
