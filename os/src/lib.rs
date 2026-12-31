//! Operating-system operations beyond the Rust standard library.
#![deny(unsafe_code)]

pub mod clock;
pub mod execution;
pub mod storage;

mod platform;

#[cfg(any(target_os = "nuttx", target_os = "linux", target_os = "macos"))]
pub(crate) mod unix_storage;
