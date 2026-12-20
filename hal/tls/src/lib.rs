//! Device TLS credential ownership. Unbound builds acquire no SDK or entropy.
#![deny(unsafe_code)]

/// Maximum TLS application record payload selected by the product profile.
pub const RECORD_BYTES: usize = match option_env!("TLS_RECORD_BYTES") {
    Some(value) => match value.as_bytes() {
        b"4096" => 4096,
        b"8192" => 8192,
        _ => panic!("invalid TLS record budget"),
    },
    None => 4096,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Unsupported,
    Busy,
    Entropy,
    Poisoned,
    InvalidInput,
    Capacity,
    Crypto,
    Authentication,
    Time,
    Io,
}

impl From<Error> for std::io::Error {
    fn from(error: Error) -> Self {
        use std::io::ErrorKind;
        match error {
            Error::Capacity => ErrorKind::OutOfMemory,
            Error::Time => ErrorKind::TimedOut,
            Error::Io => ErrorKind::ConnectionReset,
            Error::Poisoned | Error::Entropy => ErrorKind::NotConnected,
            Error::Authentication => ErrorKind::PermissionDenied,
            _ => ErrorKind::InvalidData,
        }
        .into()
    }
}

#[cfg(test)]
#[test]
fn connection_errors_preserve_the_io_failure_kind() {
    use std::io::{self, ErrorKind};
    for (error, kind) in [
        (Error::Capacity, ErrorKind::OutOfMemory),
        (Error::Authentication, ErrorKind::PermissionDenied),
        (Error::Time, ErrorKind::TimedOut),
        (Error::Io, ErrorKind::ConnectionReset),
    ] {
        assert_eq!(io::Error::from(error).kind(), kind);
    }
}

/// Progress of one bounded TLS read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadStep {
    Bytes(usize),
    Pending,
    /// The last socket operation actually blocked on input. The caller still
    /// owns transport fault detection and must service the TLS deadline.
    AwaitInput {
        until: std::time::Instant,
    },
}

#[cfg_attr(
    not(any(platform = "linux", platform = "macos", platform = "nuttx")),
    allow(dead_code)
)]
mod api;
pub use api::{CertificatePolicy, Certificates, TimeLease};
#[cfg(platform = "nuttx")]
mod entropy;
mod platform;
mod stream;
pub use stream::Stream;
mod tcp;
pub use tcp::TcpDial;
#[cfg(any(platform = "linux", platform = "macos", platform = "nuttx"))]
#[allow(unsafe_code)]
mod sdk;
pub use platform::{open, Connection, Identity};

#[cfg(feature = "probe")]
pub mod probe;
#[cfg(feature = "probe")]
use probe as write_profile;
#[cfg(not(feature = "probe"))]
mod write_profile {
    pub(crate) fn sdk<T>(write: impl FnOnce() -> T) -> T {
        write()
    }
    pub(crate) fn socket<T>(write: impl FnOnce() -> T) -> T {
        write()
    }
}
