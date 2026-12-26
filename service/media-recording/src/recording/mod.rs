//! Bounded frame-record sink using std files and a std worker thread.
#![forbid(unsafe_code)]

mod writer;
use crate::DeviceError;
use std::{fs::File, io};
pub use writer::{FileRecorder, RECORD_HEADER_BYTES, RecordedFrame, StorageLimits, read_record};

fn device_error(error: io::Error) -> DeviceError {
    // File-worker errors are terminal; Busy belongs to the live queue/barrier.
    match error.kind() {
        io::ErrorKind::TimedOut => DeviceError::Timeout,
        io::ErrorKind::Unsupported => DeviceError::Unsupported,
        io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData => DeviceError::InvalidData,
        _ => DeviceError::Io,
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Own an exclusively created, empty file for synchronous bounded recording.
/// The caller chooses the file location and access permissions using std.
/// Failed appends roll back; failed rollback permanently poisons the sink.
pub fn record_file(
    file: File,
    max_records: u64,
    max_frame_bytes: usize,
) -> Result<impl crate::Storage, DeviceError> {
    if file.metadata().map_err(crate::file::error)?.len() != 0 {
        return Err(DeviceError::InvalidData);
    }
    crate::file::RecordFile::new(file, max_records, max_frame_bytes)
}
