//! Permanent identity and exclusive acquisition of the configured display.
use crate::Error;
use core::sync::atomic::{AtomicBool, Ordering};

pub trait Sealed {}

struct Configured {
    in_use: AtomicBool,
}

static PRIMARY: Configured = Configured {
    in_use: AtomicBool::new(false),
};

impl Sealed for Configured {}
impl crate::Device for Configured {
    #[inline]
    fn id(&self) -> &'static str {
        "display"
    }

    #[inline]
    fn open(&'static self) -> Result<impl crate::Display + Send + 'static, Error> {
        crate::platform::open()
    }
}

/// Catalogue access to the sole configured display; no duplicate constructor.
pub mod construction {
    /// Return the permanent default display instance for catalogue wiring.
    #[inline]
    pub fn primary() -> &'static impl crate::Device {
        &super::PRIMARY
    }

    /// Default names used by unbound catalogues and unversioned profiles.
    pub mod devices {
        pub use super::primary as display;
        pub use super::primary as primary_display;
    }
}

// Only one instance exists, so its lease needs no stored pointer or ID.
pub(crate) struct Lease;

impl Lease {
    #[inline]
    pub(crate) fn acquire() -> Result<Self, Error> {
        if PRIMARY.in_use.swap(true, Ordering::AcqRel) {
            return Err(Error::Busy);
        }
        Ok(Self)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        PRIMARY.in_use.store(false, Ordering::Release);
    }
}
