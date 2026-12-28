//! Mounted filesystem capacity, which is not exposed by Rust std.

/// Bytes available to the process, and total bytes on the mounted volume.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Space {
    pub available: u64,
    pub total: u64,
}

pub use crate::platform::storage::space;
