//! Owns one native maintenance shell. Authentication and the SSH protocol
//! stay in the OS utility. The caller observes listener readiness and bounded
//! retirement. A timed-out or dropped session quarantines its native child.
#![deny(unsafe_code)]

mod platform;
pub use platform::{start, Session};

#[cfg(test)]
mod test_support;
