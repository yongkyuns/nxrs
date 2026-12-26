use super::ffi::execution as ffi;

pub use super::ffi::memory::{split_heap_available, HeapCopy};
pub use super::ffi::vector::with_vector_context;

#[cfg(feature = "probe")]
pub use super::ffi::probe::snapshot;

pub fn configure_current(
    priority: crate::execution::Priority,
) -> Result<(), crate::execution::Error> {
    ffi::configure(match priority {
        crate::execution::Priority::Background => env!("EXECUTION_BACKGROUND_PRIORITY")
            .parse()
            .map_err(|_| crate::execution::Error::Io)?,
        crate::execution::Priority::Normal => env!("EXECUTION_NORMAL_PRIORITY")
            .parse()
            .map_err(|_| crate::execution::Error::Io)?,
    })
}
