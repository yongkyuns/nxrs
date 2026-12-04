//! Device TLS credential ownership. Unbound builds acquire no SDK or entropy.
#![deny(unsafe_code)]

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
