//! Ordered optical acquisition on the shared monotonic device clock.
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
