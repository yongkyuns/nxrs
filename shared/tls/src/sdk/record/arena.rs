//! The SDK's bounded buffer allocator, owned by the single TLS identity.
use super::super::{Error, ffi};
use std::{
    alloc::{Layout, alloc_zeroed, dealloc},
    cell::Cell,
    ffi::c_void,
    ptr::NonNull,
};

const ALIGNMENT: usize = 16;

pub(in crate::sdk) struct Arena {
    pointer: NonNull<u8>,
    layout: Layout,
    failed: Cell<bool>,
}

impl Arena {
    pub(super) fn new(bytes: usize) -> Result<Self, Error> {
        let layout = Layout::from_size_align(bytes, ALIGNMENT).map_err(|_| Error::Capacity)?;
        // The native allocator places a header before every aligned block.
        if unsafe { ffi::mbedtls_memory_buffer_alloc_header_size() } % ALIGNMENT != 0 {
            return Err(Error::Capacity);
        }
        let pointer = NonNull::new(unsafe { alloc_zeroed(layout) }).ok_or(Error::Capacity)?;
        // SAFETY: the TLS identity exclusively owns the SDK; its arena stays at
        // this address until every native object has been retired.
        unsafe { ffi::mbedtls_memory_buffer_alloc_init(pointer.as_ptr(), bytes) };
        probe::begin(bytes);
        Ok(Self {
            pointer,
            layout,
            failed: Cell::new(false),
        })
    }

    pub(super) fn contains(&self, pointer: *mut c_void) -> bool {
        pointer.addr().wrapping_sub(self.pointer.as_ptr().addr()) < self.layout.size()
    }

    pub(super) fn calloc(&self, count: usize, size: usize) -> *mut c_void {
        // SAFETY: the sole identity is task-local and native callbacks are synchronous.
        let pointer = unsafe { ffi::mbedtls_memory_buffer_alloc_calloc(count, size) };
        if !pointer.is_null() {
            probe::sample();
        }
        pointer
    }

    pub(super) fn release(&self, pointer: *mut c_void) {
        debug_assert!(self.contains(pointer));
        // SAFETY: the caller transfers an arena allocation exactly once.
        unsafe { ffi::mbedtls_memory_buffer_alloc_release(pointer) };
        probe::sample();
    }

    pub(super) fn native_calloc(&self, count: usize, size: usize) -> *mut c_void {
        let pointer = self.calloc(count, size);
        if pointer.is_null() && count != 0 && size != 0 {
            self.failed.set(true);
        }
        pointer
    }

    pub(super) fn take_failure(&self) -> bool {
        self.failed.replace(false)
    }
}

impl Drop for Arena {
    fn drop(&mut self) {
        // SAFETY: no live Connection can outlive its borrowed Identity. Retire
        // SDK bookkeeping before clearing and releasing the reserved region.
        unsafe {
            ffi::mbedtls_memory_buffer_alloc_free();
            ffi::mbedtls_platform_zeroize(self.pointer.as_ptr().cast(), self.layout.size());
            dealloc(self.pointer.as_ptr(), self.layout);
        }
    }
}

/// Stable storage for Rust-side connection objects. It uses the same selected
/// memory owner as SDK handshake allocations and never falls back on exhaustion.
pub(in crate::sdk) struct Allocation<'a> {
    pointer: NonNull<u8>,
    layout: Layout,
    arena: Option<&'a Arena>,
}

impl<'a> Allocation<'a> {
    pub(in crate::sdk) fn new(layout: Layout, arena: Option<&'a Arena>) -> Result<Self, Error> {
        let pointer = match arena {
            Some(arena) => {
                if layout.align() > ALIGNMENT {
                    return Err(Error::Capacity);
                }
                arena.calloc(1, layout.size()).cast()
            }
            None => unsafe { alloc_zeroed(layout) },
        };
        Ok(Self {
            pointer: NonNull::new(pointer).ok_or(Error::Capacity)?,
            layout,
            arena,
        })
    }

    pub(in crate::sdk) fn pointer(&self) -> *mut u8 {
        self.pointer.as_ptr()
    }

    pub(in crate::sdk) fn len(&self) -> usize {
        self.layout.size()
    }
}

impl Drop for Allocation<'_> {
    fn drop(&mut self) {
        if let Some(arena) = self.arena {
            arena.release(self.pointer.as_ptr().cast());
        } else {
            // SAFETY: this storage is the exact allocation from new.
            unsafe { dealloc(self.pointer.as_ptr(), self.layout) };
        }
    }
}

#[cfg(feature = "probe")]
mod probe {
    use super::ffi;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    #[no_mangle]
    pub static TLS_RECONNECT_ARENA_BYTES: AtomicUsize = AtomicUsize::new(0);
    #[no_mangle]
    pub static TLS_RECONNECT_ARENA_PEAK: AtomicUsize = AtomicUsize::new(0);
    #[no_mangle]
    pub static TLS_RECONNECT_ARENA_LIVE: AtomicUsize = AtomicUsize::new(0);

    pub(super) fn begin(bytes: usize) {
        TLS_RECONNECT_ARENA_BYTES.store(bytes, Relaxed);
        TLS_RECONNECT_ARENA_PEAK.store(0, Relaxed);
        TLS_RECONNECT_ARENA_LIVE.store(0, Relaxed);
    }

    pub(super) fn sample() {
        let (mut bytes, mut blocks) = (0, 0);
        // SAFETY: one synchronous native arena owner. Include all current
        // headers (the SDK counts added headers, plus its initial one).
        unsafe {
            ffi::mbedtls_memory_buffer_alloc_cur_get(&mut bytes, &mut blocks);
            TLS_RECONNECT_ARENA_LIVE.store(bytes, Relaxed);
            bytes += (blocks + 1) * ffi::mbedtls_memory_buffer_alloc_header_size();
        }
        TLS_RECONNECT_ARENA_PEAK.fetch_max(bytes, Relaxed);
    }
}

#[cfg(not(feature = "probe"))]
mod probe {
    pub(super) fn begin(_: usize) {}
    pub(super) fn sample() {}
}
