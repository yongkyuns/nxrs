//! Bounded task-context access to the system diagnostic byte stream.
//!
//! The selected provider owns native routing and reader acquisition. Bytes may
//! contain partial or interleaved native messages; overwrite loss is unknown.
//! This capability does not qualify panic, OOM or interrupt-context reporting.

/// Maximum bytes admitted by one producer call.
pub const MAX_WRITE_LEN: usize = 256;
/// Maximum bytes copied by one reader call.
pub const MAX_READ_LEN: usize = 96;

/// Standard Unix message priorities used by the logging service.
#[derive(Clone, Copy, Debug)]
pub enum Priority {
    Error,
    Warning,
    Info,
    Debug,
}

pub use crate::platform::syslog::{open, prepare, write, Reader};
