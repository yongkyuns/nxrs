//! Single-contact touch events in display coordinates.
#![deny(unsafe_code)]

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Point {
    pub x: u16,
    pub y: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    Pressed(Point),
    Moved(Point),
    Released,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Unsupported,
    Busy,
    Io,
    InvalidReport,
}

/// The permanent identity of the configured touchscreen. Names and aliases
/// share this object; obtaining a reference does not start acquisition.
pub trait Device: ownership::Sealed + Sync {
    fn id(&self) -> &'static str;

    /// Acquire touch events through the same owner as [`open`]. The sink runs
    /// in task context and should return promptly; returning false stops acquisition.
    /// Another open returns [`Error::Busy`] until the sink, descriptor and
    /// worker retire, including after a session is dropped.
    fn open(
        &'static self,
        sink: impl FnMut(Event) -> bool + Send + 'static,
    ) -> Result<impl Session, Error>;
}

/// A running acquisition. Drop requests stop; [`Session::join`] waits for sink
/// and descriptor cleanup before the touchscreen can be acquired again.
pub trait Session {
    fn is_finished(&self) -> bool;
    fn request_stop(&mut self) -> Result<(), Error>;
    fn join(&mut self) -> Result<(), Error>;
}

#[allow(dead_code, reason = "Unbound profiles do not acquire devices.")]
mod ownership;
pub use ownership::construction;
mod platform;

/// Open the configured touchscreen, sharing ownership with named device access.
/// A sink returning false stops acquisition.
/// The sink runs in task context and should return promptly.
/// A second open returns `Busy` until the worker, sink and descriptor retire.
/// Drop requests cancellation; explicit `Session::join` waits for retirement.
pub use platform::open;

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_accessors_share_one_permanent_device() {
        let primary = construction::primary();
        assert_eq!(primary.id(), "touch");
        assert!(std::ptr::eq(primary, construction::devices::touch()));
        assert!(std::ptr::eq(
            primary,
            construction::devices::primary_touch()
        ));
    }

    #[cfg(not(platform = "nuttx"))]
    #[test]
    fn unconfigured_named_and_default_opens_are_unavailable() {
        assert!(matches!(open(|_| true), Err(Error::Unsupported)));
        assert!(matches!(
            construction::primary().open(|_| true),
            Err(Error::Unsupported)
        ));
    }
}
