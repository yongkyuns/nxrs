//! Exclusive acquisition of a profile-selected momentary button.
#![deny(unsafe_code)]

/// Failures of named button acquisition or event delivery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// The requested device or operation is unsupported by the selected profile.
    Unsupported,
    /// The resource is already acquired or an incompatible operation is active.
    Busy,
    /// The requested logical button is invalid.
    InvalidButton,
    /// The device returned an invalid button report.
    InvalidReport,
    /// Native device access or cleanup failed.
    Io,
    /// The consumer rejected event delivery.
    Delivery(messaging::DeliveryError),
}

/// Observed button state, including the initial level. Native notifications
/// may coalesce; this is a state report and does not count physical edges.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct State {
    /// Whether the momentary button was pressed at the observation.
    pub pressed: bool,
    /// Observation timestamp in monotonic device-clock microseconds.
    pub observed_us: u64,
}

/// Button state or terminal acquisition fault.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    /// One observed button state.
    State(State),
    /// Acquisition failed; inspect the retained error through join.
    Fault(Error),
}

/// Permanent profile-selected momentary button, with exclusive acquisition.
pub trait Device: ownership::Sealed + Sync {
    /// Return the canonical profile device ID.
    fn id(&self) -> &'static str;
    /// Acquire button events exclusively using a task-context delivery callback.
    fn open(
        &'static self,
        sink: impl FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static,
    ) -> Result<impl Session, Error>;
}

/// Task-context delivery. The sink admits without waiting for space or doing
/// I/O. Rejection terminates the session; join retains the original fault.
/// Dropping requests cancellation, and admission lasts through retirement.
pub trait Session {
    /// Return whether the acquisition worker has finished.
    fn is_finished(&self) -> bool;
    /// Request cancellation and wake acquisition.
    fn request_stop(&mut self) -> Result<(), Error>;
    /// Request stop and join the worker, returning its retained failure.
    fn join(&mut self) -> Result<(), Error>;
}

#[allow(dead_code, reason = "Unbound profiles do not acquire devices.")]
mod ownership;
pub use ownership::construction;
mod platform;
pub use platform::open;

#[cfg(any(test, platform = "nuttx"))]
mod source;
