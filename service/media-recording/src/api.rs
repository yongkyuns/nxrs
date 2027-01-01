//! Frame-record acceptance and flush contract; not a general filesystem API.
#![forbid(unsafe_code)]

use camera::Frame;

/// Failures reported by this capability's providers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceError {
    /// The requested recording operation is unsupported.
    Unsupported,
    /// The recording owner cannot admit another operation yet.
    Busy,
    /// Recording progress exceeded its deadline.
    Timeout,
    /// The bounded storage quota or queue is full.
    Full,
    /// File or storage I/O failed.
    Io,
    /// The frame or its metadata is invalid.
    InvalidData,
}

/// Atomic record acceptance: Err accepts nothing, including Busy/Full.
/// Physical adapters must implement this contract (e.g. committed records),
/// not expose arbitrary partial file writes as successful records.
pub trait Storage {
    /// Append one complete admitted frame including its capture metadata.
    fn append(&mut self, frame: Frame<'_>) -> Result<(), DeviceError>;
    /// Flush pending storage output, returning any I/O failure.
    fn flush(&mut self) -> Result<(), DeviceError>;
}
