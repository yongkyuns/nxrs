//! Mounted filesystem capacity, which is not exposed by Rust std.
#![deny(unsafe_code)]

mod platform;

#[cfg(any(target_os = "nuttx", target_os = "linux", target_os = "macos"))]
mod unix;

/// Bytes available to the process, and total bytes on the mounted volume.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Space {
    /// Filesystem capacity available to the calling application, in bytes.
    pub available: u64,
    /// Total reported filesystem capacity in bytes.
    pub total: u64,
}

pub use platform::space;
