pub use super::ffi::memory::{split_heap_available, HeapCopy};
pub use super::ffi::vector::with_vector_context;

#[cfg(feature = "probe")]
pub use super::ffi::probe::snapshot;

#[allow(unsafe_code)]
pub fn configure_current(
    priority: crate::execution::Priority,
) -> Result<(), crate::execution::Error> {
    let priority = match priority {
        crate::execution::Priority::Background => env!("EXECUTION_BACKGROUND_PRIORITY")
            .parse()
            .map_err(|_| crate::execution::Error::Io)?,
        crate::execution::Priority::Normal => env!("EXECUTION_NORMAL_PRIORITY")
            .parse()
            .map_err(|_| crate::execution::Error::Io)?,
    };
    // SAFETY: pthread_self identifies the calling NuttX task, and the safe
    // scalar setter preserves the native scheduling parameters.
    if unsafe { libc::pthread_setschedprio(libc::pthread_self(), priority) } == 0 {
        Ok(())
    } else {
        Err(crate::execution::Error::Io)
    }
}
