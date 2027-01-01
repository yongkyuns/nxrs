#[allow(unsafe_code)]
mod ffi;

pub use ffi::memory::{split_heap_available, HeapCopy};
pub use ffi::vector::with_vector_context;

#[cfg(feature = "probe")]
pub use ffi::probe::snapshot;

#[allow(unsafe_code)]
/// Apply the selected scheduling preference to the calling native thread.
pub fn configure_current(priority: crate::Priority) -> Result<(), crate::Error> {
    let priority = match priority {
        crate::Priority::Background => env!("EXECUTION_BACKGROUND_PRIORITY")
            .parse()
            .map_err(|_| crate::Error::Io)?,
        crate::Priority::Normal => env!("EXECUTION_NORMAL_PRIORITY")
            .parse()
            .map_err(|_| crate::Error::Io)?,
    };
    // SAFETY: pthread_self identifies the calling NuttX task, and the safe
    // scalar setter preserves the native scheduling parameters.
    if unsafe { libc::pthread_setschedprio(libc::pthread_self(), priority) } == 0 {
        Ok(())
    } else {
        Err(crate::Error::Io)
    }
}
