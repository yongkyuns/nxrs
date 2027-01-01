//! NuttX controller access implementing embedded-hal.
//!
//! On NuttX, `Bus::open` owns the configured controller descriptor and
//! implements embedded-hal I²C transactions using [`Config`]. Chip drivers
//! supply addresses and transfer buffers. The underlying driver controls
//! controller arbitration and transaction timing.
//! Each read or write is limited to 64 bytes. A transaction accepts a single
//! read, a single write, or a write followed by a read.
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
