/// Configure the calling thread; the unbound implementation reports `Unsupported`.
pub fn configure_current(_: crate::Priority) -> Result<(), crate::Error> {
    Err(crate::Error::Unsupported)
}

#[cfg(feature = "probe")]
pub fn snapshot() -> Result<crate::probe::Snapshot, crate::Error> {
    Err(crate::Error::Unsupported)
}

/// Whether distinct internal and external heaps are available in this build.
pub fn split_heap_available() -> bool {
    false
}

/// Heap-copy placeholder for targets without region-specific allocation.
pub struct HeapCopy<T: Copy>(core::convert::Infallible, core::marker::PhantomData<T>);

impl<T: Copy> HeapCopy<T> {
    /// Attempt to construct a region-specific copy; returns `Unsupported` on this target.
    pub fn new(_: &T, _: crate::memory::Region) -> Result<Self, crate::memory::Error> {
        Err(crate::memory::Error::Unsupported)
    }
}

impl<T: Copy> core::ops::Deref for HeapCopy<T> {
    type Target = T;

    fn deref(&self) -> &T {
        match self.0 {}
    }
}

/// Hosts without a separately admitted vector coprocessor need no lease.
pub fn with_vector_context<T>(operation: impl FnOnce() -> T) -> T {
    operation()
}
