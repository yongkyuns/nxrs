pub fn configure_current(_: crate::execution::Priority) -> Result<(), crate::execution::Error> {
    Err(crate::execution::Error::Unsupported)
}

#[cfg(feature = "probe")]
pub fn snapshot() -> Result<crate::execution::probe::Snapshot, crate::execution::Error> {
    Err(crate::execution::Error::Unsupported)
}

pub fn split_heap_available() -> bool {
    false
}

pub struct HeapCopy<T: Copy>(core::convert::Infallible, core::marker::PhantomData<T>);

impl<T: Copy> HeapCopy<T> {
    pub fn new(
        _: &T,
        _: crate::execution::memory::Region,
    ) -> Result<Self, crate::execution::memory::Error> {
        Err(crate::execution::memory::Error::Unsupported)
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
