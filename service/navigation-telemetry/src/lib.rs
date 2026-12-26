//! Fixed navigation telemetry protocol, bounded capture and synchronous delivery.
//! Applications own observation topology, workers, network choice and reconnects.
#![forbid(unsafe_code)]

mod clock;
pub mod collector;
pub mod export;
#[cfg(feature = "ble")]
pub mod radio;
mod snapshot;
pub mod wire;

pub use clock::ClockAnchor;
pub use export::{
    Capture, CaptureBudget, CaptureConfig, CapturePublisher, CaptureSetupError, CaptureView,
};
#[cfg(feature = "ble")]
pub use radio::{BleServices, BleStatus, BleView};
pub use snapshot::{reading_status, Position, Reading, Snapshot};
pub use wire::write_usb;

pub mod observations;
