use crate::memory::{Error, Region};
use core::{ffi::c_void, ops::Deref, ptr::NonNull};

unsafe extern "C" {
    fn execution_heap_allocate(kernel: bool, alignment: usize, size: usize) -> *mut c_void;
    fn execution_heap_member(kernel: bool, pointer: *mut c_void) -> bool;
    fn execution_heap_free(kernel: bool, pointer: *mut c_void);
}

/// Whether the native allocator has separate internal and external heaps.
pub fn split_heap_available() -> bool {
    option_env!("EXECUTION_SPLIT_HEAP") == Some("internal-kernel")
}

/// Owned immutable copy allocated in a specified native memory region.
pub struct HeapCopy<T: Copy> {
    pointer: NonNull<T>,
    kernel: bool,
}

// SAFETY: the allocation is owned, read-only and freed by a thread-safe allocator.
unsafe impl<T: Copy + Send> Send for HeapCopy<T> {}
// SAFETY: shared access only exposes a shared reference to an initialized T.
unsafe impl<T: Copy + Sync> Sync for HeapCopy<T> {}

impl<T: Copy> HeapCopy<T> {
    /// Copy bytes directly into the selected heap without a stack-sized temporary.
    pub fn new(source: &T, region: Region) -> Result<Self, Error> {
        if !split_heap_available() {
            return Err(Error::Unsupported);
        }
        Self::allocate(source, region)
    }

    pub(super) fn allocate(source: &T, region: Region) -> Result<Self, Error> {
        // The resolved profile assigns the internal region to the kernel heap.
        let kernel = region == Region::Internal;
        if size_of::<T>() == 0 {
            return Ok(Self {
                pointer: NonNull::dangling(),
                kernel,
            });
        }

        // SAFETY: T has a valid size and alignment. This provider owns the resulting allocation.
        let pointer = unsafe { execution_heap_allocate(kernel, align_of::<T>(), size_of::<T>()) };
        let copy = Self {
            pointer: NonNull::new(pointer.cast()).ok_or(Error::OutOfMemory)?,
            kernel,
        };
        let last = pointer
            .addr()
            .checked_add(size_of::<T>() - 1)
            .ok_or(Error::WrongRegion)?;
        // SAFETY: both pointers denote bytes in the allocation. The native
        // membership APIs compare addresses without dereferencing them.
        let belongs = |address| unsafe {
            execution_heap_member(kernel, address) && !execution_heap_member(!kernel, address)
        };
        if !copy.pointer.as_ptr().is_aligned()
            || !belongs(pointer)
            || !belongs(pointer.with_addr(last))
        {
            return Err(Error::WrongRegion);
        }

        // SAFETY: the fresh, aligned allocation has room for T and cannot overlap source.
        unsafe { core::ptr::copy_nonoverlapping(source, copy.pointer.as_ptr(), 1) };
        Ok(copy)
    }
}

impl<T: Copy> Deref for HeapCopy<T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: construction initializes the value and the owner keeps the allocation alive.
        unsafe { self.pointer.as_ref() }
    }
}

impl<T: Copy> Drop for HeapCopy<T> {
    fn drop(&mut self) {
        if size_of::<T>() != 0 {
            // SAFETY: the pointer belongs to this heap. T: Copy needs no drop glue.
            unsafe { execution_heap_free(self.kernel, self.pointer.as_ptr().cast()) };
        }
    }
}
