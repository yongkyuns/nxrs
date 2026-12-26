//! IMU contract and capability-local acquisition.
#![deny(unsafe_code)]
mod api;
mod clock;
#[allow(dead_code, reason = "Unbound profiles do not acquire devices.")]
mod device_state;
mod platform;
#[cfg(feature = "playback")]
mod playback;
#[cfg(any(
    test,
    feature = "playback",
    platform = "mock",
    platform = "nuttx",
    platform = "simulation"
))]
mod session;
pub mod stream;
/// Microseconds on the shared monotonic device clock used by sensor samples.
pub use acquisition::monotonic_us;
#[cfg(any(test, platform = "nuttx"))]
mod temperature;
#[cfg(test)]
mod test_support;
pub use api::{
    AppliedConfig, Config, Device, DeviceError, Event, ImuSample, Session, TemperatureReading,
};
pub use messaging::{DeliveryError, Rejected};
/// Construction for platform catalogues; applications use their named device accessors.
pub use platform::construction;
