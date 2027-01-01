//! Portable IMU samples, device access and acquisition contracts.
#![forbid(unsafe_code)]

/// Failures reported by this capability's providers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceError {
    /// The requested device or operation is unsupported by the selected profile.
    Unsupported,
    /// The resource is already acquired or an incompatible operation is active.
    Busy,
    /// The operation or source progress exceeded its allowed deadline.
    Timeout,
    /// No configured interrupt arrived before the source progress deadline.
    InterruptTimeout,
    /// The device did not produce measurements within its expected cadence.
    SampleTimeout,
    /// The device or bounded storage cannot accept additional data.
    Full,
    /// Native device access or cleanup failed.
    Io,
    /// The device returned invalid data or the requested settings are invalid.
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
    /// Return the profile-selected device settings, or `Unsupported` if absent.
    fn default_config(&self) -> Result<Config, DeviceError>;
    /// Resolve supported settings without acquiring a session.
    /// Inspect the applied values before relying on a requested rate or range.
    fn resolve(&self, config: Config) -> Result<AppliedConfig, DeviceError>;
    /// Whether this device supports die-temperature measurement.
    fn supports_temperature(&self) -> bool {
        false
    }
    /// Apply settings and acquire exclusive access. The sink runs in task
    /// context and must return promptly. A full sink can drop an event;
    /// closing the sink requests termination.
    ///
    /// # Errors
    ///
    /// Returns `Busy` if another session owns the same device, `Unsupported`
    /// for an absent device or unsupported settings, and a typed setup error
    /// if initialization fails.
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

    /// Start acquisition using the device’s configured defaults.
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

/// One paired accelerometer and gyroscope observation in sensor axes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImuSample {
    /// Sequence within this motion acquisition stream.
    pub sequence: u64,
    /// Microseconds on the shared monotonic device clock.
    pub timestamp_us: u64,
    /// True for an estimated capture time. Otherwise the timestamp is reception time.
    pub is_capture_time: bool,
    /// Nominal hardware sampling interval, independent of delivery batching.
    pub sample_interval_us: u32,
    /// Acceleration along the sensor axes in metres per second squared.
    pub accel_mps2: [f32; 3],
    /// Angular velocity along the sensor axes in radians per second.
    pub gyro_rps: [f32; 3],
}

/// One die-temperature observation using the shared monotonic clock.
/// Sequence is independent of the motion stream. A read failure retains its epoch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TemperatureReading {
    /// Sequence within the independent die-temperature stream.
    pub sequence: u64,
    /// Observation timestamp in shared monotonic device-clock microseconds.
    pub timestamp_us: u64,
    /// Die temperature in degrees Celsius, or the read error for this epoch.
    pub temperature_c: Result<f32, DeviceError>,
}

/// Normalized task-context delivery. Faults also remain observable through join().
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    /// One paired acceleration and angular-velocity observation.
    Sample(ImuSample),
    /// One die-temperature observation.
    Temperature(TemperatureReading),
    /// Terminal acquisition failure retained through join.
    Failed(DeviceError),
}

/// An active acquisition lifetime, distinct from `peripheral::imu::Imu` device
/// operations. The provider owns execution; this trait does not prescribe a
/// thread or executor. Request cancellation, then explicitly join.
/// Drop requests cancellation without blocking; the worker retains resources.
pub trait Session {
    /// Request cancellation and wake the acquisition worker.
    fn request_stop(&mut self) -> Result<(), DeviceError>;
    /// Request stop and wait for retirement. Returns the retained worker error.
    /// If cancellation cannot wake an active worker, returns `Io` and retains
    /// the handle for retry.
    fn join(&mut self) -> Result<(), DeviceError>;
    /// Report whether the worker has finished. Call `join` to reclaim it.
    fn is_finished(&self) -> bool;
    /// Events rejected because the destination was full, saturated at u32::MAX.
    fn dropped(&self) -> u32;
}
