//! Operating-system operations beyond the Rust standard library.
#![deny(unsafe_code)]

pub mod clock;
pub mod execution;
pub mod storage;
pub mod syslog;
pub mod timer;

#[cfg(any(target_os = "linux", all(target_os = "nuttx", os_support = "timer")))]
mod timerfd;

mod platform;

#[cfg(any(target_os = "nuttx", target_os = "linux", target_os = "macos"))]
pub(crate) mod unix_storage;
#[cfg(any(target_os = "nuttx", target_os = "linux", target_os = "macos"))]
pub(crate) mod unix_syslog;
