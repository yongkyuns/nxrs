//! Detector contract, portable model behavior and OS-selected acquisition.
#![no_std]
#![deny(unsafe_code)]

mod api;
pub use api::{
    Bounds, Capabilities, Config, Detection, DetectionResult, Detections, Detector, DeviceError,
    Image, ImageFormat, Score,
};
// Model compilation does not require a bound acquisition factory.
cfg_if::cfg_if! {
    if #[cfg(any(feature = "person-model", feature = "pico-model"))] {
        extern crate std;
        #[cfg_attr(
            not(any(
                platform = "linux",
                platform = "macos",
                platform = "windows",
                platform = "nuttx"
            )),
            allow(dead_code, unused_imports)
        )]
        mod model;
        #[cfg(feature = "person-model")]
        pub use model::person::{MobileNet, MODEL_SHA256 as VWW_MODEL_SHA256};
    }
}
#[cfg(feature = "pico-model")]
mod compute;
mod platform;
pub use platform::open;
#[cfg(all(feature = "probe", feature = "pico-model"))]
pub mod qualification;

/// Selected detector's execution requirements; absence means no configured detector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExecutionBudget {
    /// Stack reservation in bytes for the detector worker.
    pub stack_bytes: usize,
    /// Requested sampling interval in milliseconds.
    pub sample_interval_ms: u64,
}
mod budget;
pub use budget::execution_budget;
