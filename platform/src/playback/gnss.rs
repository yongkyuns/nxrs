//! The recorded GNSS endpoint shares the IMU playback clock and bytes.
use super::imu_factory::PLAYBACK;
use ::gnss::{construction::playback::Instance, Device};

macro_rules! declare_device {
    ($name:ident, $id:literal) => {
        static $name: Instance = Instance::new($id, &PLAYBACK);
    };
}
include!(concat!(env!("OUT_DIR"), "/gnss_config.rs"));
