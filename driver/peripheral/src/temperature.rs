//! Synchronous one-conversion temperature device contract.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Unsupported,
    Busy,
    Io,
    Gap,
    InvalidData,
}

/// The chip starts, observes and retires a conversion; the HAL owns timing
/// and resource ownership. A missing FIFO word is not a temperature reading.
pub trait Temperature {
    const CONVERSION_TIMEOUT_US: u32;

    fn initialize(&mut self) -> Result<(), Error>;
    fn start(&mut self) -> Result<(), Error>;
    fn try_read(&mut self) -> Result<Option<f32>, Error>;
    fn stop(&mut self) -> Result<(), Error>;
}
