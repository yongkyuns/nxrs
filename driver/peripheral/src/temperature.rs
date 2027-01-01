//! Synchronous one-conversion temperature device contract.
/// Failures of one-shot temperature sensor access.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// The requested sensor operation is unsupported.
    Unsupported,
    /// A prior conversion or initialization is still active.
    Busy,
    /// Sensor communication failed.
    Io,
    /// Conversion or FIFO continuity was lost.
    Gap,
    /// The returned conversion or selected configuration is invalid.
    InvalidData,
}

/// The chip starts, observes and retires a conversion; the HAL owns timing
/// and resource ownership. A missing FIFO word is not a temperature reading.
pub trait Temperature {
    /// Maximum wait for a single temperature conversion, in microseconds.
    const CONVERSION_TIMEOUT_US: u32;

    /// Initialize the temperature sensor and clear its prior state when safe.
    fn initialize(&mut self) -> Result<(), Error>;
    /// Start one conversion.
    fn start(&mut self) -> Result<(), Error>;
    /// Read a completed conversion in degrees Celsius, or `None` if it is not ready.
    fn try_read(&mut self) -> Result<Option<f32>, Error>;
    /// Stop measurement and retire any sensor-side notification or buffered data.
    fn stop(&mut self) -> Result<(), Error>;
}
