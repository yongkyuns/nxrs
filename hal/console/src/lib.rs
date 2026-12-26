//! Commissioning console, bounded binary sessions and diagnostic output.
//! Device selection and descriptor configuration stay private.
#![deny(unsafe_code)]
#[cfg(any(platform = "nuttx", test))]
mod ownership;
mod platform;
pub use platform::{open, open_binary, try_output};
