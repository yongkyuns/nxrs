//! Mounted filesystem capacity, which is not exposed by Rust std.
#![deny(unsafe_code)]

mod platform;

#[cfg(any(target_os = "nuttx", target_os = "linux", target_os = "macos"))]
mod unix;

/// Bytes available to the process, and total bytes on the mounted volume.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Space {
    pub available: u64,
    pub total: u64,
}

pub use platform::space;
