//! Controller configuration; device addresses belong to individual transactions.
#![forbid(unsafe_code)]
/// Native controller settings supplied by the board configuration.
#[derive(Clone, Copy, Debug)]
pub struct Config<'a> {
    /// Path to the registered NuttX controller.
    pub path: &'a str,
    /// Requested bus frequency in hertz. Must be nonzero.
    pub frequency: u32,
}

/// Errors from validating or performing a transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Invalid controller configuration or transaction address.
    InvalidConfig,
    /// Transfer shape or size is unsupported.
    Unsupported,
    /// Native controller I/O failed.
    Io,
}
impl embedded_hal::i2c::Error for Error {
    fn kind(&self) -> embedded_hal::i2c::ErrorKind {
        embedded_hal::i2c::ErrorKind::Other
    }
}
