//! Owned NuttX SPI device transactions using embedded-hal.
//!
//! On NuttX, `Device::open` owns the configured controller and device
//! selection and implements embedded-hal SPI device transactions using
//! [`Config`]. The native driver provides bus arbitration; the chip driver
//! supplies operations and transfer buffers.
//! A transaction transfers up to 256 bytes under one chip-select assertion.
//! Delay operations and larger transfers return `Unsupported`.
#![deny(unsafe_code)]
mod api;
pub use api::{Config, Error};

#[cfg(target_os = "nuttx")]
mod platform;
#[cfg(target_os = "nuttx")]
pub use platform::nuttx::Device;
