//! Paired accelerometer/gyroscope device operations, called in task context.

mod configuration;
pub use configuration::{select_rate, AppliedConfig, Config};

/// Failures of the shared IMU device protocol; ownership and delivery errors
/// belong to the consuming HAL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The requested configuration or operation is unsupported.
    Unsupported,
    /// The sensor settings or measured data are invalid.
    InvalidData,
    /// Sensor register access failed.
    Io,
    /// The sensor operation exceeded its allowed duration.
    Timeout,
    /// A drain could not make a coherent observation. The caller can retry.
    WouldBlock,
    /// Hardware buffering overflowed.
    Overflow,
}

/// Retention provided by the configured driver path, not the chip's marketing
/// capabilities. Neither mode guarantees lossless acquisition under overload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buffering {
    /// Ordered hardware samples, with detected overflow reported as an error.
    Fifo,
    /// Only the latest available measurement. Intermediate samples may be lost
    /// without detection; a software queue cannot recover them.
    Latest,
}

/// Sensor-axis physical values with optional capture time on the caller's clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Measurement {
    /// Optional capture time in microseconds on the caller's monotonic clock.
    pub capture_us: Option<u64>,
    /// Acceleration in metres per second squared along the sensor axes.
    pub accel_mps2: [f32; 3],
    /// Angular velocity in radians per second along the sensor axes.
    pub gyro_rps: [f32; 3],
}

/// Implemented directly by a chip driver, alongside its chip-specific API.
/// Constructors remain concrete and accept the resources that driver requires.
/// Operations are synchronous and bounded by the reported hardware data; this
/// contract creates no worker, queue, ISR callback or wait for new samples.
pub trait Imu {
    /// Default paired measurement settings supported by this implementation.
    const DEFAULT: Config;
    /// Retention behavior of the configured acquisition path.
    const BUFFERING: Buffering;
    /// Whether die temperature measurements are available.
    const TEMPERATURE_SUPPORTED: bool = false;
    /// Concrete driver settings produced by configuration resolution.
    type Settings;

    /// Resolve requirements without I/O. Only driver-supported combinations may
    /// succeed; concrete construction must apply and verify these settings.
    fn resolve(config: Config) -> Result<(Self::Settings, AppliedConfig), Error>;

    /// Read currently available complete measurements. A wake hint alone is not
    /// evidence of data. `Some(n)` counts offered measurements (zero is allowed);
    /// `None` means the consumer returned false and acquisition must stop.
    /// `now_us` supplies the same monotonic microsecond clock for every drain.
    /// Never invoke the consumer again after false. `Error::WouldBlock` defers
    /// the drain before consuming or offering samples. Other errors may follow
    /// an emitted prefix and must not imply that sample continuity was retained.
    fn read_available(
        &mut self,
        now_us: impl FnMut() -> u64,
        emit: impl FnMut(Measurement) -> bool,
    ) -> Result<Option<usize>, Error>;

    /// Enable optional die-temperature measurements during acquisition.
    fn enable_temperature(&mut self) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    /// Read the latest die temperature in degrees Celsius, without waiting.
    fn temperature_c(&mut self) -> Result<f32, Error> {
        Err(Error::Unsupported)
    }

    /// Disable sampling and sensor interrupt output before resources are freed.
    fn stop(&mut self) -> Result<(), Error>;
}
