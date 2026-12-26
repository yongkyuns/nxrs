//! Cooperative temperature conversion on the device clock.
#![deny(unsafe_code)]

use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceError {
    Unsupported,
    Busy,
    Io,
    Timeout,
    Gap,
    InvalidData,
    Closed,
}

impl From<peripheral::temperature::Error> for DeviceError {
    fn from(error: peripheral::temperature::Error) -> Self {
        use peripheral::temperature::Error;
        match error {
            Error::Unsupported => Self::Unsupported,
            Error::Busy => Self::Busy,
            Error::Io => Self::Io,
            Error::Gap => Self::Gap,
            Error::InvalidData => Self::InvalidData,
        }
    }
}

/// Temperature in degrees Celsius and an estimated conversion time on the
/// shared device clock. The uncertainty covers the observed conversion window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub temperature_c: f32,
    pub timestamp_us: u64,
    pub timestamp_uncertainty_us: u32,
}

impl Sample {
    pub fn local_instant(self) -> Option<(Instant, Duration)> {
        let (instant, conversion) = acquisition::capture_instant(self.timestamp_us)?;
        Some((
            instant,
            conversion.checked_add(Duration::from_micros(u64::from(
                self.timestamp_uncertainty_us,
            )))?,
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Progress {
    Pending(Instant),
    Sample(Sample),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Retirement {
    Pending(Instant),
    Closed,
}

/// One cooperative conversion. The application schedules measurement cadence;
/// the HAL returns its native readiness deadline. Calls made before that
/// deadline never touch the bus. Close is explicit and may also return a wait.
pub trait Session {
    fn sample(&mut self) -> Result<Progress, DeviceError>;
    fn close(&mut self) -> Result<Retirement, DeviceError>;
}

pub trait Sealed {}
pub trait Device: Sealed + Sync {
    fn open(&'static self) -> Result<impl Session + Send + 'static, DeviceError>;
}

#[allow(dead_code, reason = "Unbound profiles have no physical sensor lease.")]
mod instance;
#[allow(dead_code, reason = "Unbound profiles cannot acquire temperature.")]
mod operation;
mod platform;
pub use platform::construction;
