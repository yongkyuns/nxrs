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
