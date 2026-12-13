//! One acquisition for the configured LED endpoint, retained until its owner drops.
use crate::DeviceError;
#[cfg(target_has_atomic = "8")]
use core::sync::atomic::{AtomicBool, Ordering};

#[cfg(target_has_atomic = "8")]
static IN_USE: AtomicBool = AtomicBool::new(false);

pub(crate) struct Lease;

impl Lease {
    #[cfg(target_has_atomic = "8")]
    pub(crate) fn acquire() -> Result<Self, DeviceError> {
        IN_USE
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
        IN_USE.store(false, Ordering::Release);
    }
}
