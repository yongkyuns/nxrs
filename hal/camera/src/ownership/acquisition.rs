use core::sync::atomic::{AtomicBool, Ordering};

pub(super) struct Configured {
    in_use: AtomicBool,
}

pub(super) static PRIMARY: Configured = Configured {
    in_use: AtomicBool::new(false),
};

// Camera cleanup releases this flag explicitly: a failed DMA stop must keep
// ownership reserved even after the handle is dropped.
#[inline]
pub(crate) fn acquire() -> Result<(), crate::DeviceError> {
    PRIMARY
        .in_use
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .map(|_| ())
        .map_err(|_| crate::DeviceError::Busy)
}

#[inline]
pub(crate) fn release() {
    PRIMARY.in_use.store(false, Ordering::Release);
}
