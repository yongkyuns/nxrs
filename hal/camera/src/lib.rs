//! Acquire images from a profile-selected camera.
//!
//! Use [`open`] or a named [`Device`] to acquire a [`Camera`] and use
//! the capture module for bounded frame history. Each frame carries a
//! format, actual byte count, and source timestamp. Reserve image storage
//! according to the selected [`StreamBudget`]. Native ownership remains
//! reserved until device cleanup can safely stop DMA.
//!
//! The `replay` feature supplies explicit file replay independently of
//! hardware availability. The `software-jpeg` feature adds JPEG encoding
//! for raw frames.
#![no_std]
#![deny(unsafe_code)]

#[cfg(any(platform = "mock", test))]
extern crate alloc;
#[cfg(any(platform = "nuttx", feature = "replay", feature = "software-jpeg", test))]
extern crate std;

mod api;
#[cfg(feature = "software-jpeg")]
mod software_jpeg;
#[cfg(feature = "software-jpeg")]
pub use software_jpeg::encode_jpeg;
pub mod capture;
mod platform;
pub use api::{Camera, Capture, DeviceError, Format, Frame, FrameSelection, JpegQuality, PixelFormat};

/// Product-selected image dimensions and encoded frame storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamBudget {
    /// Image width in pixels.
    pub width: u16,
    /// Image height in pixels.
    pub height: u16,
    /// Reserved encoded JPEG capacity in bytes.
    pub jpeg_bytes: usize,
}

impl StreamBudget {
    /// Return bytes required for one packed two-byte-per-pixel image.
    pub const fn raw_bytes(self) -> usize {
        self.width as usize * self.height as usize * 2
    }
}

const fn setting(value: Option<&str>, default: usize) -> usize {
    let Some(value) = value else {
        return default;
    };
    let bytes = value.as_bytes();
    let mut result = 0;
    let mut index = 0;
    while index < bytes.len() {
        assert!(bytes[index] >= b'0' && bytes[index] <= b'9');
        result = result * 10 + (bytes[index] - b'0') as usize;
        index += 1;
    }
    result
}

/// Frame dimensions and encoded storage selected by the product build.
pub const STREAM_BUDGET: StreamBudget = StreamBudget {
    width: setting(option_env!("CAMERA_STREAM_WIDTH"), 320) as u16,
    height: setting(option_env!("CAMERA_STREAM_HEIGHT"), 240) as u16,
    jpeg_bytes: setting(option_env!("CAMERA_JPEG_BUFFER_BYTES"), 153600),
};

/// The permanent identity of the configured camera. Names and aliases share
/// this object; a reference does not acquire it. Opening reserves ownership
/// until the handle drops after safe cleanup. If drop cannot stop DMA safely,
/// ownership and DMA buffers remain reserved until reboot.
pub trait Device: ownership::Sealed + Sync {
    /// Return the canonical profile device ID.
    fn id(&self) -> &'static str;
    /// Acquire exclusive camera access until the handle is safely retired.
    fn open(&'static self) -> Result<impl Camera + 'static, DeviceError>;
}

#[allow(dead_code, reason = "Unbound profiles do not acquire devices.")]
mod ownership;
pub use ownership::construction;

/// Acquire the configured camera, sharing ownership with named device access.
/// The implementation type is private on every platform.
pub fn open() -> Result<impl Camera, DeviceError> {
    platform::open()
}

cfg_if::cfg_if! {
    if #[cfg(feature = "replay")] {
        pub mod replay;
        // These names always refer to explicit file replay.
        pub use replay::{open as camera, open as replay, ReplayCamera};
    }
}

// Scripted fixtures are explicitly selected, never an implicit live fallback.
#[cfg(platform = "mock")]
pub use platform::{CameraAction, MockCamera, FORMAT};

#[cfg(test)]
mod test_support;
#[cfg(test)]
#[allow(unused_imports)]
use test_support::mock_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_accessors_share_one_permanent_device() {
        let primary = construction::primary();
        assert_eq!(primary.id(), "camera");
        assert!(core::ptr::eq(primary, construction::devices::camera()));
        assert!(core::ptr::eq(
            primary,
            construction::devices::primary_camera()
        ));
    }

    #[cfg(not(any(platform = "mock", platform = "nuttx")))]
    #[test]
    fn unconfigured_named_and_default_opens_are_unavailable() {
        assert!(matches!(open(), Err(DeviceError::Unsupported)));
        assert!(matches!(
            construction::primary().open(),
            Err(DeviceError::Unsupported)
        ));
    }
}
