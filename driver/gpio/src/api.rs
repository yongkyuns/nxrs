/// Native registration polarity; the endpoint must already use this edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    /// Notify on a low-to-high electrical transition.
    Rising,
    /// Notify on a high-to-low electrical transition.
    Falling,
}

/// Failures of GPIO resource acquisition and access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The requested pin or interrupt mode is unavailable.
    Unsupported,
    /// Native pin access or registration failed.
    Io,
}

impl embedded_hal::digital::Error for Error {
    fn kind(&self) -> embedded_hal::digital::ErrorKind {
        embedded_hal::digital::ErrorKind::Other
    }
}
