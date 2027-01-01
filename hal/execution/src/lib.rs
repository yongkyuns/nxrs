//! Calling-thread scheduling, memory placement and optional resource observations.
//! `std::thread` still owns creation, joins and waits.
#![deny(unsafe_code)]

mod platform;
/// Scheduling preference mapped to the calling thread's native policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    /// Lower-priority background work.
    Background,
    /// Normal application work.
    Normal,
}
/// Failure to configure the calling thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The target does not provide this scheduling operation.
    Unsupported,
    /// Native scheduling control failed.
    Io,
}
pub use crate::platform::{configure_current, with_vector_context};

#[cfg(feature = "probe")]
pub mod probe;

/// Owned, immutable copies for targets with separate internal and external heaps.
pub mod memory {
    use core::fmt;

    pub use crate::platform::{split_heap_available, HeapCopy};

    /// Requested memory region for a separately allocated immutable copy.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Region {
        /// Internal memory heap.
        Internal,
        /// External memory heap.
        External,
    }

    /// Failure to allocate a copy in the requested memory region.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Error {
        /// The target does not provide region-specific heaps.
        Unsupported,
        /// The requested heap could not allocate the copy.
        OutOfMemory,
        /// The native allocator returned storage outside the requested region.
        WrongRegion,
    }

    impl fmt::Display for Error {
        fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
            output.write_str(match self {
                Self::Unsupported => "separate internal and external heaps are unavailable",
                Self::OutOfMemory => "the selected heap could not allocate the copy",
                Self::WrongRegion => "the allocator returned storage outside the selected region",
            })
        }
    }
}
