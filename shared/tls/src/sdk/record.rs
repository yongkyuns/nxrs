//! TLS operation scratch and optional reserved SDK connection storage.
use super::{Error, ffi};
mod arena;
pub(super) use arena::Allocation;
use arena::Arena;
use std::{
    alloc::{Layout, alloc_zeroed, dealloc},
    cell::{Cell, UnsafeCell},
    ffi::c_void,
    ptr::{self, NonNull},
};

// PSA copies the nonce, associated data, input and output. Record slots
// include the profile-selected TLS content limit and room for GCM record overhead.
const SMALL: usize = 32;
const LARGE: usize = crate::RECORD_BYTES + 64;
const SLOTS: [(usize, usize); 4] = [
    (0, SMALL),
    (SMALL, SMALL),
    (2 * SMALL, LARGE),
    (2 * SMALL + LARGE, LARGE),
];
const BYTES: usize = 2 * (SMALL + LARGE);
const PINNED_HANDSHAKE_BYTES: usize = 12 * 1024;
const PAIRING_HANDSHAKE_BYTES: usize = 4 * 1024;
const CONNECTION_BYTES: usize = 2048;

#[derive(Clone, Copy)]
#[repr(u8)]
enum Fault {
    None = 0,
    Capacity,
    Allocator,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Mode {
    Idle = 0,
    Record,
    #[cfg(feature = "pairing")]
    Pairing,
}

#[repr(C, align(16))]
struct Workspace {
    bytes: UnsafeCell<[u8; BYTES]>,
    used: Cell<u8>,
    mode: Cell<Mode>,
    fault: Cell<Fault>,
    setup: Cell<bool>,
    pool: Option<ConnectionPool>,
    arena: Option<Arena>,
}

const POOL_ALIGNMENT: usize = 16;

struct ConnectionPool {
    pointer: NonNull<u8>,
    layout: Layout,
    records: Slots,
    contexts: [Slots; 3],
}

struct Slots {
    offset: usize,
    requested: usize,
    count: u8,
    used: Cell<u8>,
}

impl Slots {
    fn new(offset: usize, requested: usize, count: u8) -> Self {
        Self {
            offset,
            requested,
            count,
            used: Cell::new(0),
        }
    }

    fn stride(&self) -> usize {
        self.requested.next_multiple_of(POOL_ALIGNMENT)
    }

    fn bytes(&self) -> usize {
        self.stride() * usize::from(self.count)
    }

    fn available(&self) -> u32 {
        u32::from(self.count) - self.used.get().count_ones()
    }

    fn allocate(&self, base: NonNull<u8>) -> *mut c_void {
        let index = self.used.get().trailing_ones();
        if index >= u32::from(self.count) {
            return ptr::null_mut();
        }
        self.used.set(self.used.get() | (1 << index));
        // SAFETY: the selected slot is free and wholly inside the live layout.
        let pointer = unsafe {
            base.as_ptr()
                .add(self.offset + index as usize * self.stride())
        };
        unsafe { pointer.write_bytes(0, self.requested) };
        pointer.cast()
    }

    fn release(&self, base: NonNull<u8>, pointer: *mut c_void) -> bool {
        let offset = pointer
            .addr()
            .wrapping_sub(base.as_ptr().addr() + self.offset);
        let stride = self.stride();
        if offset >= self.bytes() || !offset.is_multiple_of(stride) {
            return false;
        }
        self.used.set(self.used.get() & !(1 << (offset / stride)));
        true
    }
}

impl ConnectionPool {
    fn new(connections: usize) -> Result<Self, Error> {
        if !(1..=4).contains(&connections) {
            return Err(Error::InvalidInput);
        }
        // The SDK supplies the exact sizes used by its calloc calls in setup.
        let record = unsafe { ffi::tls_record_buffer_size() };
        let sizes = unsafe {
            [
                ffi::tls_handshake_size(),
                ffi::tls_ssl_session_size(),
                ffi::tls_ssl_transform_size(),
            ]
        };
        if !(1..=LARGE).contains(&record)
            || sizes.iter().enumerate().any(|(index, &size)| {
                !(1..=LARGE).contains(&size) || size == record || sizes[..index].contains(&size)
            })
        {
            return Err(Error::Capacity);
        }
        let records = Slots::new(0, record, (2 * connections) as u8);
        let mut bytes = records.bytes();
        let contexts = sizes.map(|size| {
            let slots = Slots::new(bytes, size, connections as u8);
            bytes += slots.bytes();
            slots
        });
        let layout = Layout::from_size_align(bytes, POOL_ALIGNMENT).map_err(|_| Error::Capacity)?;
        let pointer = NonNull::new(unsafe { alloc_zeroed(layout) }).ok_or(Error::Capacity)?;
        Ok(Self {
            pointer,
            layout,
            records,
            contexts,
        })
    }

    fn can_setup(&self) -> bool {
        self.records.available() >= 2 && self.contexts.iter().all(|slots| slots.available() > 0)
    }

    fn allocate(&self, len: usize) -> Option<*mut c_void> {
        std::iter::once(&self.records)
            .chain(&self.contexts)
            .find(|slots| slots.requested == len)
            .map(|slots| slots.allocate(self.pointer))
    }

    fn release(&self, pointer: *mut c_void) -> bool {
        self.records.release(self.pointer, pointer)
            || self
                .contexts
                .iter()
                .any(|slots| slots.release(self.pointer, pointer))
    }
}

impl Drop for ConnectionPool {
    fn drop(&mut self) {
        // SAFETY: the identity owns the backing allocation and excludes live
        // SDK calls and callbacks during teardown.
        unsafe {
            ffi::mbedtls_platform_zeroize(self.pointer.as_ptr().cast(), self.layout.size());
            dealloc(self.pointer.as_ptr(), self.layout);
        }
    }
}

thread_local! {
    // An address, with no thread-local destructor. The identity owns the
    // backing memory even when the identity itself lives in thread-local storage.
    static WORKSPACE: Cell<*const Workspace> = const { Cell::new(ptr::null()) };
}

pub(super) struct Memory(NonNull<Workspace>);
impl Memory {
    pub(super) fn prepare() -> Result<Self, Error> {
        let pointer =
            NonNull::new(unsafe { alloc_zeroed(Layout::new::<Workspace>()) }.cast::<Workspace>())
                .ok_or(Error::Capacity)?;
        // SAFETY: all other fields admit zero. Initialize the owned option before
        // registering the workspace for synchronous native callbacks.
        unsafe {
            ptr::addr_of_mut!((*pointer.as_ptr()).pool).write(None);
            ptr::addr_of_mut!((*pointer.as_ptr()).arena).write(None);
        };
        WORKSPACE.with(|slot| slot.set(pointer.as_ptr()));
        Ok(Self(pointer))
    }

    pub(super) fn reserve_connections(&mut self, connections: usize) -> Result<(), Error> {
        // SAFETY: a mutable identity borrow excludes connections and active SDK calls.
        let workspace = unsafe { self.0.as_mut() };
        if workspace.pool.is_some() {
            return Err(Error::Busy);
        }
        workspace.pool = Some(ConnectionPool::new(connections)?);
        Ok(())
    }

    pub(super) fn reserve_reconnects(
        &mut self,
        connections: usize,
        pinned: bool,
    ) -> Result<(), Error> {
        let workspace = unsafe { self.0.as_mut() };
        if workspace.pool.is_some() || workspace.arena.is_some() {
            return Err(Error::Busy);
        }
        let pool = ConnectionPool::new(connections)?;
        // One active SDK operation shares handshake scratch; live connections
        // also retain their own certificate, BIO and retry state in the arena.
        let handshake_bytes = if pinned {
            PINNED_HANDSHAKE_BYTES
        } else {
            PAIRING_HANDSHAKE_BYTES
        };
        let bytes = handshake_bytes + connections * CONNECTION_BYTES;
        let arena = Arena::new(bytes)?;
        workspace.pool = Some(pool);
        workspace.arena = Some(arena);
        Ok(())
    }

    pub(super) fn allocate(&self, layout: Layout) -> Result<Allocation<'_>, Error> {
        let workspace = unsafe { self.0.as_ref() };
        Allocation::new(layout, workspace.arena.as_ref())
    }

    pub(super) fn take_capacity_fault(&self) -> bool {
        unsafe { self.0.as_ref() }
            .arena
            .as_ref()
            .is_some_and(Arena::take_failure)
    }

    pub(super) fn setup(&self) -> Result<Setup<'_>, Error> {
        // SAFETY: the live identity owns this workspace.
        let workspace = unsafe { self.0.as_ref() };
        if workspace.mode.get() != Mode::Idle || workspace.setup.get() {
            return Err(Error::Busy);
        }
        if let Some(pool) = &workspace.pool {
            if !pool.can_setup() {
                return Err(Error::Capacity);
            }
            workspace.setup.set(true);
        }
        Ok(Setup(workspace))
    }

    pub(super) fn enter(&self) -> Result<Scope<'_>, Error> {
        self.enter_mode(Mode::Record)
    }

    #[cfg(feature = "pairing")]
    pub(super) fn enter_pairing(&self) -> Result<Scope<'_>, Error> {
        self.enter_mode(Mode::Pairing)
    }

    fn enter_mode(&self, mode: Mode) -> Result<Scope<'_>, Error> {
        // SAFETY: the live owner keeps this workspace allocated.
        let workspace = unsafe { self.0.as_ref() };
        if workspace.mode.get() != Mode::Idle || workspace.setup.get() {
            return Err(Error::Busy);
        }
        if workspace.used.get() != 0 {
            return Err(Error::Crypto);
        }
        workspace.mode.set(mode);
        workspace.fault.set(Fault::None);
        Ok(Scope(workspace))
    }
}
impl Drop for Memory {
    fn drop(&mut self) {
        WORKSPACE.with(|slot| slot.set(ptr::null()));
        // SAFETY: the SDK owner retires its native state before this storage.
        unsafe {
            self.0.as_ptr().drop_in_place();
            let pointer = self.0.as_ptr().cast();
            ffi::mbedtls_platform_zeroize(pointer, size_of::<Workspace>());
            dealloc(pointer.cast(), Layout::new::<Workspace>());
        }
    }
}

pub(super) struct Setup<'a>(&'a Workspace);
impl Drop for Setup<'_> {
    fn drop(&mut self) {
        self.0.setup.set(false);
    }
}

fn workspace<T>(use_workspace: impl FnOnce(Option<&Workspace>) -> T) -> T {
    WORKSPACE.with(|slot| {
        // SAFETY: Memory registers the allocation on its owning thread and
        // deregisters it after all synchronous SDK calls and teardown return.
        use_workspace(unsafe { slot.get().as_ref() })
    })
}

pub(super) struct Scope<'a>(&'a Workspace);
impl Scope<'_> {
    pub(super) fn finish(self) -> Result<(), Error> {
        if self.0.used.get() != 0 {
            return Err(Error::Crypto);
        }
        match self.0.fault.get() {
            Fault::None => Ok(()),
            Fault::Capacity => Err(Error::Capacity),
            Fault::Allocator => Err(Error::Crypto),
        }
    }
}
impl Drop for Scope<'_> {
    fn drop(&mut self) {
        self.0.mode.set(Mode::Idle);
    }
}

/// Mbed TLS allocation callback. Setup and record I/O have distinct slots.
#[no_mangle]
extern "C" fn tls_record_calloc(count: usize, size: usize) -> *mut c_void {
    let record = workspace(|workspace| {
        let workspace = workspace?;
        if workspace.setup.get() {
            if let Some((pool, len)) = workspace.pool.as_ref().zip(count.checked_mul(size)) {
                if let Some(pointer) = pool.allocate(len) {
                    return Some(pointer);
                }
            }
        }
        let len = count.checked_mul(size);
        match workspace.mode.get() {
            Mode::Idle => {
                return workspace
                    .arena
                    .as_ref()
                    .map(|arena| arena.native_calloc(count, size));
            }
            Mode::Record => {}
            #[cfg(feature = "pairing")]
            Mode::Pairing => {
                // The pinned TLS 1.2 PSK handshake uses record-sized PSA
                // staging during a step. Other sizes use the selected arena.
                // Scope::finish checks that the SDK freed all scratch slots.
                if !len.is_some_and(|len| (4096..=LARGE).contains(&len)) {
                    return workspace
                        .arena
                        .as_ref()
                        .map(|arena| arena.native_calloc(count, size));
                }
            }
        }
        if let Some(len) = len {
            for (i, (offset, capacity)) in SLOTS.into_iter().enumerate() {
                let bit = 1 << i;
                if len <= capacity && workspace.used.get() & bit == 0 {
                    workspace.used.set(workspace.used.get() | bit);
                    // SAFETY: this free slot is within the live allocation,
                    // and the SDK has exclusive use until its paired free.
                    let ptr = unsafe { workspace.bytes.get().cast::<u8>().add(offset) };
                    unsafe { ptr.write_bytes(0, len) };
                    return Some(ptr.cast());
                }
            }
        }
        workspace.fault.set(Fault::Capacity);
        Some(ptr::null_mut())
    });
    // SAFETY: owners without an arena retain the SDK's ordinary heap policy.
    record.unwrap_or_else(|| unsafe { ffi::calloc(count, size) })
}

/// Mbed TLS free callback. The SDK supplies a pointer from its paired allocator.
#[no_mangle]
unsafe extern "C" fn tls_record_free(pointer: *mut c_void) {
    if pointer.is_null() {
        return;
    }
    let released = workspace(|workspace| {
        let Some(workspace) = workspace else {
            return false;
        };
        if workspace
            .pool
            .as_ref()
            .is_some_and(|pool| pool.release(pointer))
        {
            return true;
        }
        for (i, (offset, _)) in SLOTS.into_iter().enumerate() {
            if pointer.cast() == workspace.bytes.get().cast::<u8>().wrapping_add(offset) {
                let bit = 1 << i;
                if workspace.used.get() & bit == 0 {
                    workspace.fault.set(Fault::Allocator);
                }
                workspace.used.set(workspace.used.get() & !bit);
                return true;
            }
        }
        if let Some(arena) = workspace
            .arena
            .as_ref()
            .filter(|arena| arena.contains(pointer))
        {
            arena.release(pointer);
            return true;
        }
        if workspace.mode.get() == Mode::Record {
            // Retire the object with its original allocator. A release from
            // the shared heap here violates the pinned record-I/O contract.
            workspace.fault.set(Fault::Allocator);
        }
        false
    });
    if !released {
        // SAFETY: a non-slot pointer is an SDK allocation from libc calloc.
        unsafe { ffi::free(pointer) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdk_setup_contexts_use_reserved_slots_and_clear_reused_storage() {
        let mut memory = Memory::prepare().unwrap();
        memory.reserve_connections(2).unwrap();
        let pool = unsafe { memory.0.as_ref() }.pool.as_ref().unwrap();
        for context in &pool.contexts {
            let size = context.requested;
            let _setup = memory.setup().unwrap();
            let first = tls_record_calloc(1, size);
            let second = tls_record_calloc(1, size);
            let start = pool.pointer.as_ptr().addr() + context.offset;
            assert_eq!(first.addr(), start);
            assert_eq!(second.addr(), start + context.stride());
            assert!(tls_record_calloc(1, size).is_null());

            // SAFETY: first and second are exclusive live SDK allocations.
            unsafe {
                first.cast::<u8>().write_bytes(0x5a, size);
                tls_record_free(first);
            }
            let reused = tls_record_calloc(1, size);
            assert_eq!(reused, first);
            // SAFETY: reused is live for exactly size bytes.
            unsafe {
                assert!(
                    std::slice::from_raw_parts(reused.cast::<u8>(), size)
                        .iter()
                        .all(|byte| *byte == 0)
                );
                tls_record_free(reused);
                tls_record_free(second);
            }
        }
        assert!(memory.setup().is_ok());
    }

    #[cfg(feature = "pairing")]
    #[test]
    fn pairing_scratch_is_reused_only_after_the_sdk_releases_it() {
        let memory = Memory::prepare().unwrap();
        let scope = memory.enter_pairing().unwrap();
        let scratch = tls_record_calloc(1, 4120);
        let setup = tls_record_calloc(1, 56);
        assert!(!setup.is_null());
        let bytes = unsafe { memory.0.as_ref() }.bytes.get().cast::<u8>();
        assert_eq!(scratch.cast::<u8>(), bytes.wrapping_add(2 * SMALL));
        // SAFETY: both pointers are live SDK allocations.
        unsafe {
            tls_record_free(setup);
            scratch.cast::<u8>().write_bytes(0x5a, 4120);
        }
        assert_eq!(scope.finish(), Err(Error::Crypto));
        assert!(matches!(memory.enter_pairing(), Err(Error::Crypto)));
        unsafe { tls_record_free(scratch) };

        let scope = memory.enter_pairing().unwrap();
        let reused = tls_record_calloc(1, 4120);
        assert_eq!(reused, scratch);
        // SAFETY: reused is a live SDK allocation of 4120 bytes.
        unsafe {
            assert!(
                std::slice::from_raw_parts(reused.cast::<u8>(), 4120)
                    .iter()
                    .all(|byte| *byte == 0)
            );
            tls_record_free(reused);
        }
        assert_eq!(scope.finish(), Ok(()));
    }
}
