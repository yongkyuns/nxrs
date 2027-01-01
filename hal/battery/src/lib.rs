//! On-demand battery state of charge and power-source telemetry.
#![deny(unsafe_code)]

pub use peripheral::battery::{Battery, BatteryPresence, ChargeState, Status};

/// Failures of profile-selected battery observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// No compatible battery capability is configured.
    Unsupported,
    /// The device is temporarily occupied.
    Busy,
    /// Reading battery status failed.
    Io,
}

/// Permanent profile-selected battery device providing on-demand status.
pub trait Device {
    /// Take a snapshot. Absent or unknown cell presence and unavailable estimates are
    /// represented in `Status`. An I/O failure fails the read.
    fn status(&self) -> Result<Status, Error>;
}

mod platform;

/// Construction is reserved for device catalogues and qualification.
pub use platform::construction;
