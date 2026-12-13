//! LED contract and capability-local acquisition.
#![no_std]
#![deny(unsafe_code)]
#[cfg(any(platform = "nuttx", test))]
extern crate std;
mod api;
pub use api::{Device, DeviceError, Led, LedSet};
#[allow(dead_code, reason = "Unbound profiles do not acquire devices.")]
mod ownership;
pub use ownership::construction;
mod platform;
pub use platform::open;
#[cfg(platform = "mock")]
pub use platform::MockLeds;
// Retain the existing qualified native type without importing every backend item.
#[cfg(platform = "nuttx")]
pub use platform::UserLeds;

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
