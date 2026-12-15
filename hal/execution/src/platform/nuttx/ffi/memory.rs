use crate::memory::{Error, Region};
use core::{ffi::c_void, ops::Deref, ptr::NonNull};

unsafe extern "C" {
    fn execution_external_heap_start() -> usize;
    fn execution_external_heap_end() -> usize;
    fn execution_heap_allocate(internal: bool, alignment: usize, size: usize) -> *mut c_void;
    fn execution_heap_free(internal: bool, pointer: *mut c_void);
}

fn external_range() -> core::ops::Range<usize> {
    // SAFETY: the provider reports the bounds of its initialized user heap.
    unsafe { execution_external_heap_start()..execution_external_heap_end() }
}

pub fn split_heap_available() -> bool {
    !external_range().is_empty()
}

pub struct HeapCopy<T: Copy> {
    pointer: NonNull<T>,
    internal: bool,
}

// SAFETY: the allocation is owned, read-only and freed by a thread-safe allocator.
unsafe impl<T: Copy + Send> Send for HeapCopy<T> {}
// SAFETY: shared access only exposes a shared reference to an initialized T.
unsafe impl<T: Copy + Sync> Sync for HeapCopy<T> {}

impl<T: Copy> HeapCopy<T> {
    /// Copy bytes directly into the selected heap without a stack-sized temporary.
    pub fn new(source: &T, region: Region) -> Result<Self, Error> {
        let external = external_range();
        if external.is_empty() {
            return Err(Error::Unsupported);
        }
        let internal = region == Region::Internal;
        if size_of::<T>() == 0 {
            return Ok(Self {
                pointer: NonNull::dangling(),
                internal,
            });
        }

        // SAFETY: T has a valid size and alignment. This provider owns the resulting allocation.
        let pointer = unsafe { execution_heap_allocate(internal, align_of::<T>(), size_of::<T>()) };
        let copy = Self {
            pointer: NonNull::new(pointer.cast()).ok_or(Error::OutOfMemory)?,
            internal,
        };
        let start = pointer.addr();
        let end = start
            .checked_add(size_of::<T>())
            .ok_or(Error::WrongRegion)?;
        let in_region = if internal {
            end <= external.start || start >= external.end
        } else {
            start >= external.start && end <= external.end
        };
        if !in_region || !copy.pointer.as_ptr().is_aligned() {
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
            unsafe { execution_heap_free(self.internal, self.pointer.as_ptr().cast()) };
        }
    }
}
