//! Acquire ordered photoplethysmography (PPG) light-intensity samples.
//!
//! Open a named optical [`Device`] and deliver [`Event`] values to a
//! nonblocking task-context sink. The applied configuration describes the
//! sensor sampling behavior. A rejected sample, overflow, or loss of timing
//! continuity ends acquisition and retains a [`Fault`] through
//! [`Session::join`].
//!
//! Samples carry a sequence, estimated acquisition epoch, and timestamp
//! uncertainty. This is a raw optical measurement for experimental wellness
//! processing. Interpret physiological data in a separate consumer.
#![deny(unsafe_code)]

mod api;
pub use api::{Device, DeviceError, Event, Fault, JoinError, Sample, Session, TimestampSource};
pub use peripheral::ppg::AppliedConfig;

#[allow(dead_code, reason = "Unbound profiles do not acquire optical samples.")]
mod capture;
#[allow(dead_code, reason = "Unbound profiles do not fit optical timestamps.")]
mod clock;

mod platform;
pub use platform::construction;
