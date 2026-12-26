//! Generic NuttX IMU acquisition over `peripheral::imu::Imu`.
#[cfg(not(test))]
use super::{events, gpio_resource};
use crate::device_state;
#[cfg(feature = "playback")]
pub use crate::playback::construction as playback;
#[cfg(test)]
use test_support::{ffi as events, gpio_resource};
mod device;
mod instance;
mod signal;

#[cfg_attr(test, allow(unused_imports))]
pub use crate::platform::unbound::devices::secondary as unavailable_secondary;
pub use instance::Instance;

#[cfg(test)]
mod instance_tests;
#[cfg(test)]
#[path = "../../../tests/support/mod.rs"]
mod test_support;
