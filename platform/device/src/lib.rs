//! Access the named devices selected by the product profile.
//!
//! Each enabled capability provides accessors for its configured devices.
//! Import the capability's `Device` trait to open a session. Pass that device
//! or its session to services that need it. Aliases identify the same physical
//! instance and preserve its exclusive-acquisition rules.
//!
//! Build firmware with `cargo nxrs build` to resolve the product's profile.
//! The host API reference includes selected capability features; additional
//! device names depend on the profile used for the firmware build.
//!
//! # Examples
//!
//! Switch logical LED 0 on and then off if it is supported. Build this
//! example with a profile that selects an LED device and enables the `led`
//! capability.
//!
//! ```no_run
//! # #[cfg(feature = "led")]
//! # fn main() -> Result<(), led::DeviceError> {
//! use led::{Device, Led};
//!
//! let mut leds = device::led::primary_led().open()?;
//! if leds.supported().contains(0) {
//!     leds.set(0, true)?;
//!     leds.set(0, false)?;
//! }
//! # Ok(())
//! # }
//! # #[cfg(not(feature = "led"))]
//! # fn main() {}
//! ```
#![forbid(unsafe_code)]

#[cfg(feature = "audio")]
cfg_if::cfg_if! {
    if #[cfg(device_binding = "audio:nuttx")] {
        #[path = "nuttx/audio.rs"]
        mod audio_factory;
        pub use audio_factory::devices as audio;
    } else {
        pub use ::audio::construction::devices as audio;
    }
}

#[cfg(feature = "imu")]
cfg_if::cfg_if! {
    if #[cfg(device_binding = "imu:playback")] {
        #[path = "playback/imu.rs"]
        mod imu_factory;
        pub use imu_factory::devices as imu;
    } else if #[cfg(device_binding = "imu:nuttx")] {
        #[cfg(feature = "i2c")]
        use ::i2c as resource;
        #[cfg(feature = "spi")]
        use ::spi as spi_resource;
        #[path = "nuttx/imu.rs"]
        mod imu_factory;
        pub use imu_factory::devices as imu;
    } else {
        pub use ::imu::construction::devices as imu;
    }
}

/// Default IMU selected by the profile. Named instances remain in `device::imu`.
#[cfg(feature = "imu")]
pub use self::imu::primary_imu as imu;

#[cfg(feature = "gnss")]
cfg_if::cfg_if! {
    if #[cfg(device_binding = "gnss:playback")] {
        #[path = "playback/gnss.rs"]
        mod gnss_factory;
        pub use gnss_factory::devices as gnss;
    } else if #[cfg(device_binding = "gnss:nuttx")] {
        #[path = "nuttx/gnss.rs"]
        mod gnss_factory;
        pub use gnss_factory::devices as gnss;
    } else {
        pub use ::gnss::construction::devices as gnss;
    }
}

#[cfg(all(feature = "probe", feature = "imu"))]
pub mod probe;

#[cfg(feature = "led")]
cfg_if::cfg_if! {
    if #[cfg(device_binding = "led:nuttx")] {
        #[path = "nuttx/led.rs"]
        mod led_factory;
        pub use led_factory::devices as led;
    } else {
        pub use ::led::construction::devices as led;
    }
}

#[cfg(feature = "battery")]
cfg_if::cfg_if! {
    if #[cfg(device_binding = "battery:nuttx")] {
        #[path = "nuttx/battery.rs"]
        mod battery_factory;
        pub use battery_factory::devices as battery;
    } else {
        pub use ::battery::construction::devices as battery;
    }
}

#[cfg(feature = "ppg")]
cfg_if::cfg_if! {
    if #[cfg(device_binding = "ppg:nuttx")] {
        #[path = "nuttx/ppg.rs"]
        mod ppg_factory;
        pub use ppg_factory::devices as ppg;
    } else {
        pub use ::ppg::construction::devices as ppg;
    }
}

/// Default optical sensor selected by the profile.
#[cfg(feature = "ppg")]
pub use self::ppg::primary_ppg as ppg;

#[cfg(feature = "temperature")]
cfg_if::cfg_if! {
    if #[cfg(device_binding = "temperature:nuttx")] {
        #[path = "nuttx/temperature.rs"]
        mod temperature_factory;
        pub use temperature_factory::devices as temperature;
    } else {
        pub use ::temperature::construction::devices as temperature;
    }
}

#[cfg(feature = "temperature")]
pub use self::temperature::primary_temperature as temperature;

#[cfg(feature = "display")]
cfg_if::cfg_if! {
    if #[cfg(device_binding = "display:nuttx")] {
        #[path = "nuttx/display.rs"]
        mod display_factory;
        pub use display_factory::devices as display;
    } else {
        pub use ::display::construction::devices as display;
    }
}

#[cfg(feature = "touch")]
cfg_if::cfg_if! {
    if #[cfg(device_binding = "touch:nuttx")] {
        #[path = "nuttx/touch.rs"]
        mod touch_factory;
        pub use touch_factory::devices as touch;
    } else {
        pub use ::touch::construction::devices as touch;
    }
}

#[cfg(feature = "button")]
cfg_if::cfg_if! {
    if #[cfg(device_binding = "button:nuttx")] {
        #[path = "nuttx/button.rs"]
        mod button_factory;
        pub use button_factory::devices as button;
    } else {
        pub use ::button::construction::devices as button;
    }
}

#[cfg(feature = "camera")]
cfg_if::cfg_if! {
    if #[cfg(device_binding = "camera:nuttx")] {
        #[path = "nuttx/camera.rs"]
        mod camera_factory;
        pub use camera_factory::devices as camera;
    } else {
        pub use ::camera::construction::devices as camera;
    }
}
