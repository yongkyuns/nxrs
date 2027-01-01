//! Synchronous control of a camera sensor, independent of frame acquisition.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Unsupported,
    InvalidData,
    Io,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Jpeg,
    Rgb565,
    Yuyv,
}

/// The sensor's configured physical output. Capture storage and delivery
/// remain the responsibility of the camera provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    pub width: u16,
    pub height: u16,
    pub fps: u16,
    pub encoding: Encoding,
    pub jpeg_quality: Option<u8>,
}

pub trait Sensor {
    const NAME: &'static str;
    const MODE: Mode;

    fn probe(&mut self) -> Result<(), Error>;
    fn configure(&mut self, wait_ms: impl FnMut(u32) -> Result<(), Error>) -> Result<(), Error>;

    /// Minimum measured frame rate required to admit the configured sensor
    /// after startup. None leaves startup cadence unconstrained.
    fn startup_minimum_fps(&self) -> Option<u16> {
        None
    }

    fn set_jpeg_quality(&mut self, _quality: u8) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}
