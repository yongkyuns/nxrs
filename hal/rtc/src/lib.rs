//! Direct access to a hardware real-time clock. Use `std::time::SystemTime::now`
//! for ordinary wall time and `std::time::Instant` for elapsed time.
#![deny(unsafe_code)]
#![deny(missing_docs)]

use std::time::SystemTime;

/// Failures of hardware clock access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// No configured hardware clock.
    Unsupported,
    /// Requested time is outside the representable range.
    InvalidTime,
    /// Hardware clock access failed.
    Io,
}

/// Synchronous hardware clock access through the selected provider.
/// An application is responsible for establishing whether its UTC source is trusted.
pub trait Clock {
    /// Read the hardware clock at whole-second resolution. `None` means the
    /// device reports the clock is unset or unavailable. Some devices can
    /// only report that the counter is running. The caller owns time trust.
    fn read(&self) -> Result<Option<SystemTime>, Error>;

    /// Set UTC time between the Unix epoch and the end of year 2099. Fractions
    /// of a second are discarded. NuttX also synchronizes its system clock.
    fn set(&mut self, time: SystemTime) -> Result<(), Error>;
}

mod platform;
pub use platform::open;
