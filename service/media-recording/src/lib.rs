//! Frame recording contracts and explicit software recording.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(any(feature = "recording", test))]
extern crate std;

mod api;
pub use api::{DeviceError, Storage};
pub use camera::{Capture, Format, Frame, PixelFormat};
#[cfg(any(feature = "recording", test))]
mod file;
#[cfg(any(feature = "recording", test))]
mod record;
#[cfg(feature = "recording")]
pub mod recording;
