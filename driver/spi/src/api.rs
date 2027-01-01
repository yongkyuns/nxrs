/// Native controller settings supplied by the board configuration.
#[derive(Clone, Copy, Debug)]
pub struct Config<'a> {
    /// Path to the registered NuttX controller.
    pub path: &'a str,
    /// BSP selection index in NuttX's SPIDEV_USER namespace, not a GPIO number.
    pub chip_select: u16,
    /// Requested bus frequency in hertz. Must be nonzero.
    pub frequency: u32,
    /// Standard SPI mode, 0 through 3; transactions are 8-bit, MSB first.
    pub mode: u8,
}

/// Errors from validating or performing a transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Invalid controller configuration.
    InvalidConfig,
    /// Transfer shape or size is unsupported.
    Unsupported,
    /// Native controller I/O failed.
    Io,
}
impl embedded_hal::spi::Error for Error {
    fn kind(&self) -> embedded_hal::spi::ErrorKind {
        embedded_hal::spi::ErrorKind::Other
    }
}
