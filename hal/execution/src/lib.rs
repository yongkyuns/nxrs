//! Calling-thread scheduling, memory placement and optional resource observations.
//! `std::thread` still owns creation, joins and waits.
#![no_std]
#![deny(unsafe_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    Background,
    Normal,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Unsupported,
    Io,
}
mod platform;
pub use platform::{configure_current, with_vector_context};

#[cfg(feature = "probe")]
pub mod probe;

/// Owned, immutable copies for targets with separate internal and external heaps.
pub mod memory {
    use core::fmt;

    pub use crate::platform::{split_heap_available, HeapCopy};

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Region {
        Internal,
        External,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Error {
        Unsupported,
        OutOfMemory,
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
