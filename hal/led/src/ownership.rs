//! Permanent identity and exclusive acquisition of the one configured LED set.
use crate::DeviceError;
#[cfg(target_has_atomic = "8")]
use core::sync::atomic::{AtomicBool, Ordering};

struct Configured {
    #[cfg(target_has_atomic = "8")]
    in_use: AtomicBool,
}

static PRIMARY: Configured = Configured {
    #[cfg(target_has_atomic = "8")]
    in_use: AtomicBool::new(false),
};

impl crate::api::Sealed for Configured {}
impl crate::Device for Configured {
    #[inline]
    fn id(&self) -> &'static str {
        "led"
    }

    #[inline]
    fn open(&'static self) -> Result<impl crate::Led + Send + 'static, DeviceError> {
        crate::platform::open()
    }
}

/// Catalogue access to the sole configured instance; no duplicate constructor.
pub mod construction {
    /// Return the permanent default LED set for catalogue construction.
    #[inline]
    pub fn primary() -> &'static impl crate::Device {
        &super::PRIMARY
    }

    /// Default names used by mock and unbound catalogues.
    pub mod devices {
        pub use super::primary as led;
        pub use super::primary as primary_led;
    }
}

// Only one instance exists, so its lease needs no stored pointer or ID.
pub(crate) struct Lease;

impl Lease {
    #[cfg(target_has_atomic = "8")]
    pub(crate) fn acquire() -> Result<Self, DeviceError> {
        PRIMARY
            .in_use
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| DeviceError::Busy)?;
        Ok(Self)
    }

    // Core-only fixtures without atomic CAS can construct isolated mock state,
    // but cannot promise safe global admission without a target critical section.
    #[cfg(not(target_has_atomic = "8"))]
    pub(crate) fn acquire() -> Result<Self, DeviceError> {
        Err(DeviceError::Unsupported)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        #[cfg(target_has_atomic = "8")]
        PRIMARY.in_use.store(false, Ordering::Release);
    }
}
