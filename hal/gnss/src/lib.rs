//! Receive satellite navigation fixes, time reports, and receiver events.
//!
//! Select a named receiver through the device catalogue and open it using
//! [`Device`]. The [`GnssFix`] uses WGS84 coordinates, includes a monotonic
//! measurement epoch shared with other sensors, and may carry receiver UTC.
//! A [`Event::NoFix`] reports loss of a solution while acquisition continues.
//!
//! Deliver events to a bounded, nonblocking task-context sink. The
//! [`Session`] retains failure and counts full-destination rejections.
//! Request cancellation and join before reopening the receiver.
#![cfg_attr(target_os = "none", no_std)]
#![deny(unsafe_code)]
#[cfg(not(target_os = "none"))]
#[cfg_attr(not(any(test, platform = "nuttx")), allow(dead_code))]
pub mod aiding;
mod api;
#[cfg(not(target_os = "none"))]
mod clock;
#[cfg(not(target_os = "none"))]
pub mod stream;
#[cfg(not(target_os = "none"))]
pub use acquisition::monotonic_us;
#[cfg(not(target_os = "none"))]
pub use aiding::AidingHandle;
pub use api::{
    Constellation, Device, DeviceError, Event, FixQuality, GnssFix, PpsTime, SatelliteReport,
    SatelliteSignal, SatelliteStatus, Session, TimeReport,
};
pub use messaging::{DeliveryError, Rejected};
#[cfg(not(platform = "nuttx"))]
mod fixtures;
mod platform;
#[cfg(feature = "playback")]
mod playback;
#[cfg(any(test, platform = "nuttx"))]
mod pps;
#[cfg(any(test, platform = "nuttx"))]
mod receiver;
#[cfg(any(
    test,
    feature = "playback",
    platform = "mock",
    platform = "nuttx",
    platform = "simulation"
))]
mod session;
/// Construction is reserved for device catalogues and qualification.
pub use platform::construction;

#[cfg(test)]
mod session_tests;
#[cfg(test)]
mod test_support;
#[cfg(test)]
use test_support::mock_tests;
