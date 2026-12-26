//! Exclusive acquisition of a profile-selected momentary button.
#![deny(unsafe_code)]

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Unsupported,
    Busy,
    InvalidButton,
    InvalidReport,
    Io,
    Delivery(messaging::DeliveryError),
}

/// Observed button state, including the initial level. Native notifications
/// may coalesce; this is a state report and does not count physical edges.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct State {
    pub pressed: bool,
    pub observed_us: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    State(State),
    Fault(Error),
}

pub trait Device: ownership::Sealed + Sync {
    fn id(&self) -> &'static str;
    fn open(
        &'static self,
        sink: impl FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static,
    ) -> Result<impl Session, Error>;
}

/// Task-context delivery. The sink admits without waiting for space or doing
/// I/O. Rejection terminates the session; join retains the original fault.
/// Dropping requests cancellation, and admission lasts through retirement.
pub trait Session {
    fn is_finished(&self) -> bool;
    fn request_stop(&mut self) -> Result<(), Error>;
    fn join(&mut self) -> Result<(), Error>;
}

#[allow(dead_code, reason = "Unbound profiles do not acquire devices.")]
mod ownership;
pub use ownership::construction;
mod platform;
pub use platform::open;

#[cfg(any(test, platform = "nuttx"))]
mod source;
