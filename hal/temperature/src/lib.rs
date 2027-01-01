//! Read temperatures using an application-scheduled conversion.
//!
//! Open a named [`Device`] and call [`Session::sample`]. If the result is
//! [`Progress::Pending`], wait until the returned deadline before calling
//! again. Conversion uses the caller's existing task and creates no worker
//! or per-sample queue. Each [`Sample`] has a monotonic timestamp and an
//! uncertainty bound for the observed conversion window.
//!
//! Call [`Session::close`] and honor any retirement deadline before reopening.
//! Physical thermal accuracy requires separate target qualification.
#![deny(unsafe_code)]

use std::time::{Duration, Instant};

/// Failures of temperature sensor acquisition, conversion, or retirement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceError {
    /// The requested device or operation is unsupported by the selected profile.
    Unsupported,
    /// The resource is already acquired or an incompatible operation is active.
    Busy,
    /// Native device access or cleanup failed.
    Io,
    /// The operation or source progress exceeded its allowed deadline.
    Timeout,
    /// Conversion continuity is lost and the missing extent is unknown.
    Gap,
    /// The device returned invalid data or the requested settings are invalid.
    InvalidData,
    /// The temperature session is closed.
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
    /// Measured temperature in degrees Celsius.
    pub temperature_c: f32,
    /// Estimated conversion epoch in monotonic microseconds.
    pub timestamp_us: u64,
    /// Uncertainty of the estimated epoch in microseconds.
    pub timestamp_uncertainty_us: u32,
}

impl Sample {
    /// Convert the timestamp to the local wait clock and combine both uncertainty bounds.
    /// Returns `None` if the conversion is unavailable or the bound overflows.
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

/// Progress of one temperature conversion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Progress {
    /// Wait until this instant before checking conversion progress again.
    Pending(Instant),
    /// A completed conversion.
    Sample(Sample),
}

/// Progress of retiring an outstanding conversion and closing the device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Retirement {
    /// Wait until this instant before retrying close.
    Pending(Instant),
    /// The conversion and device have been retired.
    Closed,
}

/// One cooperative conversion. The application schedules measurement cadence;
/// the HAL returns its native readiness deadline. Calls made before that
/// deadline never touch the bus. Close is explicit and may also return a wait.
pub trait Session {
    /// Start or continue one conversion, returning a wait deadline or sample.
    fn sample(&mut self) -> Result<Progress, DeviceError>;
    /// Retire the conversion and release ownership when closed.
    fn close(&mut self) -> Result<Retirement, DeviceError>;
}

/// Reserved for canonical device construction and qualification.
pub trait Sealed {}
/// A profile-selected temperature sensor with exclusive acquisition.
pub trait Device: Sealed + Sync {
    /// Acquire the sensor or return a typed initialization or availability error.
    fn open(&'static self) -> Result<impl Session + Send + 'static, DeviceError>;
}

#[allow(dead_code, reason = "Unbound profiles have no physical sensor lease.")]
mod instance;
#[allow(dead_code, reason = "Unbound profiles cannot acquire temperature.")]
mod operation;
mod platform;
pub use platform::construction;
