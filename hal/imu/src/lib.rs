//! Acquire timestamped accelerometer and gyroscope measurements.
//!
//! Applications select a named IMU through the device catalogue and use
//! [`Device`] to resolve settings and open a [`Session`]. The selected driver
//! reports the applied sampling rate and ranges. Each sample contains physical
//! values and a timestamp on the monotonic clock shared by the sensor streams.
//!
//! Acquisition delivers [`Event`] values in task context. Use a bounded,
//! nonblocking sink. A full sink can lose events; check [`Session::dropped`]
//! and retain sequence numbers when continuity matters. Stop and join the
//! session before opening the same device again.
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
/// Construction for device catalogues; applications use their named device accessors.
pub use platform::construction;
