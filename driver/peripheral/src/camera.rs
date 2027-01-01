//! Synchronous control of a camera sensor, independent of frame acquisition.

/// Failures of camera sensor control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The sensor does not support the operation or requested mode.
    Unsupported,
    /// The sensor identity or requested configuration is invalid.
    InvalidData,
    /// Register access or hardware initialization failed.
    Io,
}

/// Native frame format produced by the configured sensor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    /// Variable-length JPEG-encoded image.
    Jpeg,
    /// RGB565 packed pixels, 16 bits per pixel.
    Rgb565,
    /// Packed YUV 4:2:2 pixels.
    Yuyv,
}

/// The sensor's configured physical output. Capture storage and delivery
/// remain the responsibility of the camera provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mode {
    /// Frame width in pixels.
    pub width: u16,
    /// Frame height in pixels.
    pub height: u16,
    /// Nominal frames per second.
    pub fps: u16,
    /// Sensor output encoding.
    pub encoding: Encoding,
    /// JPEG quality setting when the configured encoding supports it.
    pub jpeg_quality: Option<u8>,
}

/// Synchronous sensor control performed before and during capture.
pub trait Sensor {
    /// Model name used to identify the physical sensor.
    const NAME: &'static str;
    /// Native output mode configured by this implementation.
    const MODE: Mode;

    /// Verify that the expected sensor is present.
    fn probe(&mut self) -> Result<(), Error>;
    /// Apply the native output mode using the caller's millisecond wait function.
    fn configure(&mut self, wait_ms: impl FnMut(u32) -> Result<(), Error>) -> Result<(), Error>;

    /// Minimum measured frame rate required to admit the configured sensor
    /// after startup. None leaves startup cadence unconstrained.
    fn startup_minimum_fps(&self) -> Option<u16> {
        None
    }

    /// Change JPEG quality when supported by the sensor.
    fn set_jpeg_quality(&mut self, _quality: u8) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}
