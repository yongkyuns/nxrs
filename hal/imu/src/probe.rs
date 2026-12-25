//! Optional task-context IMU diagnostics.
use crate::DeviceError;

/// One die-temperature register observation on the shared monotonic clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TemperatureReading {
    pub timestamp_us: u64,
    pub temperature_c: Result<f32, DeviceError>,
}
