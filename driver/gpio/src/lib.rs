//! Owned NuttX digital pins and interrupt registrations.
//!
//! NuttX supplies `Input`, `Output`, and `Interrupt` for preconfigured
//! device endpoints. Use embedded-hal digital operations and borrow the
//! registered interrupt's file for cancellable task-context readiness.
//! Failed interrupt unregister is retained through the cleanup hook.
#![deny(unsafe_code)]
mod api;
pub use api::{Edge, Error};

#[cfg(target_os = "nuttx")]
mod platform;
#[cfg(target_os = "nuttx")]
pub use platform::nuttx::{Input, Interrupt, Output};
