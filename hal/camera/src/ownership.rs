//! Permanent identity and exclusive acquisition of the configured camera.
pub trait Sealed {}

cfg_if::cfg_if! {
    if #[cfg(any(platform = "nuttx", platform = "mock", test))] {
        mod acquisition;
        use acquisition as selected;
        pub(crate) use selected::{acquire, release};
    } else {
        mod unbound;
        use unbound as selected;
    }
}

use selected::{Configured, PRIMARY};

impl Sealed for Configured {}
impl crate::Device for Configured {
    #[inline]
    fn id(&self) -> &'static str {
        "camera"
    }

    #[inline]
    fn open(&'static self) -> Result<impl crate::Camera + 'static, crate::DeviceError> {
        crate::platform::open()
    }
}

/// Catalogue access to the sole configured camera; no duplicate constructor.
pub mod construction {
    #[cfg(all(platform = "nuttx", feature = "native-sensor"))]
    pub use crate::platform::sensor::Slot as SensorSlot;
    /// Return the permanent default camera instance for catalogue construction.
    #[inline]
    pub fn primary() -> &'static impl crate::Device {
        &super::PRIMARY
    }

    /// Default names used by unbound catalogues and unversioned profiles.
    pub mod devices {
        pub use super::primary as camera;
        pub use super::primary as primary_camera;
    }
}
