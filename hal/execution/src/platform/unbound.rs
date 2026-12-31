pub fn configure_current(_: crate::Priority) -> Result<(), crate::Error> {
    Err(crate::Error::Unsupported)
}

#[cfg(feature = "probe")]
pub fn snapshot() -> Result<crate::probe::Snapshot, crate::Error> {
    Err(crate::Error::Unsupported)
}

pub fn split_heap_available() -> bool {
    false
}

pub struct HeapCopy<T: Copy>(core::convert::Infallible, core::marker::PhantomData<T>);

impl<T: Copy> HeapCopy<T> {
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
