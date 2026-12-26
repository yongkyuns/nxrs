//! Exercise the native ownership wrapper with caller-owned test arenas.
pub use os::execution;
use os::execution::memory::{self, Error, Region};
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering::Relaxed};

#[path = "../src/platform/nuttx/ffi/memory.rs"]
mod native;

type Value = [u32; 4];

static EXTERNAL: AtomicPtr<Value> = AtomicPtr::new(ptr::null_mut());
static INTERNAL: AtomicPtr<Value> = AtomicPtr::new(ptr::null_mut());
static NEXT_ALLOCATION: AtomicPtr<Value> = AtomicPtr::new(ptr::null_mut());
static FREED: AtomicUsize = AtomicUsize::new(0);

#[unsafe(no_mangle)]
extern "C" fn execution_heap_member(kernel: bool, pointer: *mut c_void) -> bool {
    let start = if kernel { &INTERNAL } else { &EXTERNAL }
        .load(Relaxed)
        .addr();
    (start..start + size_of::<Value>()).contains(&pointer.addr())
}

#[unsafe(no_mangle)]
extern "C" fn execution_heap_allocate(_: bool, alignment: usize, bytes: usize) -> *mut c_void {
    assert_eq!(
        (alignment, bytes),
        (align_of::<Value>(), size_of::<Value>())
    );
    NEXT_ALLOCATION.swap(ptr::null_mut(), Relaxed).cast()
}

#[unsafe(no_mangle)]
extern "C" fn execution_heap_free(_: bool, _: *mut c_void) {
    FREED.fetch_add(1, Relaxed);
}

#[test]
fn heap_copy_checks_placement_and_releases_failed_allocations() {
    let mut internal = [0; 4];
    let mut external = [0; 4];
    let weights = [1, 2, 3, 4];
    EXTERNAL.store(&mut external, Relaxed);

    INTERNAL.store(&mut internal, Relaxed);
    assert!(!native::split_heap_available());
    assert!(!memory::split_heap_available());
    assert!(matches!(
        native::HeapCopy::new(&weights, Region::External),
        Err(Error::Unsupported)
    ));
    assert!(matches!(
        memory::HeapCopy::new(&weights, Region::External),
        Err(Error::Unsupported)
    ));

    for (region, pointer) in [
        (Region::External, &raw mut external),
        (Region::Internal, &raw mut internal),
    ] {
        NEXT_ALLOCATION.store(pointer, Relaxed);
        let copy = native::HeapCopy::allocate(&weights, region).unwrap();
        assert_eq!(*copy, weights);
    }

    NEXT_ALLOCATION.store(EXTERNAL.load(Relaxed), Relaxed);
    assert!(matches!(
        native::HeapCopy::allocate(&weights, Region::Internal),
        Err(Error::WrongRegion)
    ));
    INTERNAL.store(EXTERNAL.load(Relaxed), Relaxed);
    NEXT_ALLOCATION.store(EXTERNAL.load(Relaxed), Relaxed);
    assert!(matches!(
        native::HeapCopy::allocate(&weights, Region::Internal),
        Err(Error::WrongRegion)
    ));
    assert!(matches!(
        native::HeapCopy::allocate(&weights, Region::External),
        Err(Error::OutOfMemory)
    ));
    assert_eq!(FREED.load(Relaxed), 4);
}
