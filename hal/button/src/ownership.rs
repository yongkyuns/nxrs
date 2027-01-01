use crate::{Error, Event, Session};
use core::sync::atomic::{AtomicBool, Ordering};

pub trait Sealed {}
struct Configured(AtomicBool);
static PRIMARY: Configured = Configured(AtomicBool::new(false));

impl Sealed for Configured {}
impl crate::Device for Configured {
    fn id(&self) -> &'static str {
        "button"
    }

    fn open(
        &'static self,
        sink: impl FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static,
    ) -> Result<impl Session, Error> {
        crate::platform::open(sink)
    }
}

/// Canonical button construction for device catalogues.
pub mod construction {
    /// Return the permanent default button instance.
    pub fn primary() -> &'static impl crate::Device {
        &super::PRIMARY
    }
    /// Named button accessors for the selected provider.
    pub mod devices {
        pub use super::primary as button;
        pub use super::primary as primary_button;
    }
}

pub(crate) struct Lease;

impl Lease {
    pub(crate) fn acquire() -> Result<Self, Error> {
        if PRIMARY.0.swap(true, Ordering::AcqRel) {
            return Err(Error::Busy);
        }
        Ok(Self)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        PRIMARY.0.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Device as _;

    #[test]
    fn aliases_share_a_permanent_exclusive_owner() {
        let a = construction::devices::button();
        let b = construction::devices::primary_button();
        assert_eq!(a.id(), "button");
        assert!(core::ptr::eq(a, b));
        let lease = Lease::acquire().unwrap();
        assert!(matches!(Lease::acquire(), Err(Error::Busy)));
        drop(lease);
        assert!(Lease::acquire().is_ok());
    }
}
