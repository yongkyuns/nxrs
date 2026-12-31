//! Bounded task-context access to the system diagnostic byte stream.
//!
//! The selected provider owns native routing and reader acquisition. Bytes may
//! contain partial or interleaved native messages; overwrite loss is unknown.
//! This capability does not qualify panic, OOM or interrupt-context reporting.

#![deny(unsafe_code)]

mod platform;
mod types;

#[cfg(any(platform = "nuttx", platform = "linux"))]
mod lease;
#[cfg(any(platform = "nuttx", platform = "linux", platform = "macos"))]
mod unix;

pub use platform::{open, prepare, write, Reader};
pub use types::{Priority, MAX_READ_LEN, MAX_WRITE_LEN};
