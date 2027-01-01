//! Permanent identity and exclusive acquisition of the configured microphone.
use crate::{Capture, DeviceError, Event, OrderedStream, Stream};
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
        "audio"
    }

    #[inline]
    fn open(&'static self) -> Result<impl Capture, DeviceError> {
        crate::platform::open()
    }

    #[inline]
    fn stream(&'static self) -> Result<impl Stream, DeviceError> {
        crate::platform::stream()
    }

    #[inline]
    fn ordered<
        S: for<'a> FnMut(Event<'a>) -> messaging::DeliveryResult<Event<'a>> + Send + 'static,
    >(
        &'static self,
        sink: S,
    ) -> Result<impl OrderedStream, DeviceError> {
        crate::platform::ordered(sink)
    }
}

/// Catalogue access to the sole configured microphone; no duplicate constructor.
pub mod construction {
    /// Return the permanent default microphone instance for catalogue wiring.
    #[inline]
    pub fn primary() -> &'static impl crate::Device {
        &super::PRIMARY
    }

    /// Default names used by unbound catalogues and unversioned profiles.
    pub mod devices {
        pub use super::primary as audio;
        pub use super::primary as primary_audio;
    }
}

// Only one instance exists, so its lease needs no stored pointer or ID.
pub(crate) struct Lease;

impl Lease {
    #[inline]
    pub(crate) fn acquire() -> Result<Self, DeviceError> {
        if PRIMARY.in_use.swap(true, Ordering::AcqRel) {
            return Err(DeviceError::Busy);
        }
        Ok(Self)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        PRIMARY.in_use.store(false, Ordering::Release);
    }
}
