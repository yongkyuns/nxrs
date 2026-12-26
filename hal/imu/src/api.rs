//! Portable IMU samples, device access and acquisition contracts.
#![forbid(unsafe_code)]

/// Failures reported by this capability's providers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceError {
    Unsupported,
    Busy,
    Timeout,
    /// No configured interrupt arrived before the source progress deadline.
    InterruptTimeout,
    /// The device did not produce measurements within its expected cadence.
    SampleTimeout,
    Full,
    Io,
    InvalidData,
}

pub use peripheral::imu::{AppliedConfig, Config};

pub trait Sealed {}

/// A permanent, profile-selected device. References may be shared; acquisition
/// is exclusive and checked at runtime through this object. Catalogue aliases share
/// that object. Public construction is reserved for catalogue wiring and HAL
/// qualification; the product build checks direct consumer use of that module.
pub trait Device: Sealed + Sync {
    /// Canonical profile device ID; aliases return the same identity.
    fn id(&self) -> &'static str;
    fn default_config(&self) -> Result<Config, DeviceError>;
    fn resolve(&self, config: Config) -> Result<AppliedConfig, DeviceError>;
    /// Whether this device supports die-temperature measurement.
    fn supports_temperature(&self) -> bool {
        false
    }
    fn open<S: FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static>(
        &'static self,
        config: Config,
        sink: S,
    ) -> Result<(impl Session + Send + 'static, AppliedConfig), DeviceError>;

    /// Acquire motion and, when supported, one die-temperature reading per second.
    /// Unsupported temperature hardware still supplies ordinary motion events.
    fn open_with_temperature<
        S: FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static,
    >(
        &'static self,
        config: Config,
        sink: S,
    ) -> Result<(impl Session + Send + 'static, AppliedConfig), DeviceError> {
        self.open(config, sink)
    }

    fn open_default<S: FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static>(
        &'static self,
        sink: S,
    ) -> Result<impl Session + Send + 'static, DeviceError> {
        self.open(self.default_config()?, sink)
            .map(|(session, _)| session)
    }
}

pub(crate) struct Unconfigured;

impl Session for Unconfigured {
    fn request_stop(&mut self) -> Result<(), DeviceError> {
        Ok(())
    }
    fn join(&mut self) -> Result<(), DeviceError> {
        Ok(())
    }
    fn is_finished(&self) -> bool {
        true
    }
    fn dropped(&self) -> u32 {
        0
    }
}

impl From<peripheral::imu::Error> for DeviceError {
    fn from(error: peripheral::imu::Error) -> Self {
        use peripheral::imu::Error;
        match error {
            Error::Unsupported => Self::Unsupported,
            Error::InvalidData => Self::InvalidData,
            Error::Io => Self::Io,
            Error::Timeout | Error::WouldBlock => Self::Timeout,
            Error::Overflow => Self::Full,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImuSample {
    pub sequence: u64,
    /// Microseconds on the shared monotonic device clock.
    pub timestamp_us: u64,
    /// True for an estimated capture time. Otherwise the timestamp is reception time.
    pub is_capture_time: bool,
    /// Nominal hardware sampling interval, independent of delivery batching.
    pub sample_interval_us: u32,
    pub accel_mps2: [f32; 3],
    pub gyro_rps: [f32; 3],
}

/// One die-temperature observation using the shared monotonic clock.
/// Sequence is independent of the motion stream. A read failure retains its epoch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TemperatureReading {
    pub sequence: u64,
    pub timestamp_us: u64,
    pub temperature_c: Result<f32, DeviceError>,
}

/// Normalized task-context delivery. Faults also remain observable through join().
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Sample(ImuSample),
    Temperature(TemperatureReading),
    Failed(DeviceError),
}

/// An active acquisition lifetime, distinct from `peripheral::imu::Imu` device
/// operations. The provider owns execution; this trait does not prescribe a
/// thread or executor. Request cancellation, then explicitly join.
/// Drop requests cancellation without blocking; the worker retains resources.
pub trait Session {
    fn request_stop(&mut self) -> Result<(), DeviceError>;
    fn join(&mut self) -> Result<(), DeviceError>;
    fn is_finished(&self) -> bool;
    /// Events rejected because the destination was full, saturated at u32::MAX.
    fn dropped(&self) -> u32;
}
