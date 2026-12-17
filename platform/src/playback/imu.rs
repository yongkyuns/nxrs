//! Canonical IMU devices using the build-selected recording.
#[allow(
    unused_imports,
    reason = "Only one-IMU catalogues need the secondary fallback."
)]
pub use ::imu::construction::playback::unavailable_secondary;
use ::imu::{construction::playback::Instance, Device};

macro_rules! declare_device {
    ($name:ident, $id:literal, $lane:literal, $stack:literal) => {
        static $name: Instance = Instance::new($id, &PLAYBACK, $lane, $stack);
    };
}
include!(concat!(env!("OUT_DIR"), "/imu_config.rs"));
