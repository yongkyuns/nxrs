//! Bounded typed telemetry publication over caller-owned byte streams.
//! Capabilities own message schemas, encoding and delivery policy.
#![forbid(unsafe_code)]

pub mod collector;
pub mod logs;
pub mod publication;
