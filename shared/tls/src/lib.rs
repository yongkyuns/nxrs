//! Device TLS credential ownership. Unbound builds acquire no SDK or entropy.
#![deny(unsafe_code)]

/// TLS 1.2 PSK AES-128-GCM pairing record overhead: 5-byte header, 8-byte
/// explicit nonce and 16-byte authentication tag.
pub const PAIRING_RECORD_OVERHEAD_BYTES: usize = 5 + 8 + 16;

/// Maximum TLS application record payload selected by the product profile.
pub const RECORD_BYTES: usize = match option_env!("TLS_RECORD_BYTES") {
    Some(value) => match value.as_bytes() {
        b"4096" => 4096,
        b"8192" => 8192,
        _ => panic!("invalid TLS record budget"),
    },
    None => 4096,
};

/// Failure of TLS setup, authentication, time validation, or transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// No selected TLS provider supports this operation.
    Unsupported,
    /// The required native identity or connection resource is occupied.
    Busy,
    /// Cryptographic entropy initialization or refresh failed.
    Entropy,
    /// The identity has a retained failure and cannot admit new work.
    Poisoned,
    /// Supplied identity, certificate, buffer or protocol parameters are invalid.
    InvalidInput,
    /// The configured storage cannot hold the requested data.
    Capacity,
    /// A native cryptographic operation failed.
    Crypto,
    /// Peer or certificate validation failed.
    Authentication,
    /// A trusted time source or lease is invalid or expired.
    Time,
    /// The underlying byte transport failed.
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
    /// Number of plaintext bytes returned by the read.
    Bytes(usize),
    /// No plaintext bytes yet. Another bounded read turn may progress without ingress.
    Pending,
    /// The last socket operation actually blocked on input. The caller still
    /// owns transport fault detection and must service the TLS deadline.
    AwaitInput {
        /// Monotonic instant when the caller should next try to read.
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
