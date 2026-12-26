//! Operating-system operations beyond the Rust standard library.
#![deny(unsafe_code)]

pub mod clock;
pub mod execution;
pub mod syslog;

mod platform;
