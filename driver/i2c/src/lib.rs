//! NuttX controller access implementing embedded-hal.
#![deny(unsafe_code)]
mod api;
pub use api::{Config, Error};

#[cfg(target_os = "nuttx")]
mod platform;
#[cfg(target_os = "nuttx")]
pub use platform::nuttx::Bus;

/// Native board registration only; ordinary consumers own a device file.
#[cfg(target_os = "nuttx")]
#[doc(hidden)]
pub use platform::nuttx::Controller;
