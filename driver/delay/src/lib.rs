//! Hardware timing through the OS, for synchronous embedded-hal drivers.
#![deny(unsafe_code)]

#[cfg(target_os = "nuttx")]
#[path = "platform/nuttx/mod.rs"]
mod nuttx;
#[cfg(target_os = "nuttx")]
pub use nuttx::Delay;
