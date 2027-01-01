//! Own a hardware reset watchdog. The profile selects an inherited deadline
//! or a timer that application code can arm and feed explicitly.
#![deny(unsafe_code)]

/// Failures of hardware watchdog acquisition or control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceError {
    /// The requested device or operation is unsupported by the selected profile.
    Unsupported,
    /// The resource is already acquired or an incompatible operation is active.
    Busy,
    /// Native device access or cleanup failed.
    Io,
    /// The current hardware or lifecycle state does not permit the operation.
    InvalidState,
    /// The requested watchdog timeout is outside the provider's supported range.
    InvalidTimeout,
}

/// One exclusive reset watchdog. Dropping the handle leaves the timer running.
/// For inherited deadlines, disarm only after health and firmware confirmation.
pub trait ArmedWatchdog {
    /// Explicitly cancel the reset watchdog; report failure if it cannot be disarmed.
    fn disarm(&mut self) -> Result<(), DeviceError>;
}

/// An application-armed reset timer. Feed only after checking application health.
pub trait RuntimeWatchdog: ArmedWatchdog {
    /// Feed the armed watchdog to renew its current deadline.
    fn feed(&mut self) -> Result<(), DeviceError>;
}

mod platform;
pub use platform::{adopt, arm, release_inherited};
