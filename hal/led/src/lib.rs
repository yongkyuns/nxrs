//! Control a profile-selected set of indicator LEDs.
//!
//! Use [`open`] for the default LED set or open a named device from the device
//! catalogue. The [`Led`] handle owns exclusive access. Query
//! [`Led::supported`] before setting an index.
//!
//! The operation is synchronous and the driver determines its execution time.
//! Set an output explicitly if its final state matters before releasing the
//! handle. An unbound build returns [`DeviceError::Unsupported`].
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
