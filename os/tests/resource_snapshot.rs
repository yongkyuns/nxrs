//! Check native-value translation on the host; this is not a target ABI or
//! physical CPU-clock measurement. The production provider remains unbound.
#![cfg(feature = "probe")]

pub use os::execution;
use os::execution::Error;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

#[path = "../src/platform/nuttx/ffi/probe.rs"]
mod native;

static CASE: AtomicU8 = AtomicU8::new(0);

#[no_mangle]
unsafe extern "C" fn execution_resource_snapshot(
    heap: *mut i64,
    kernel_heap: *mut i64,
    stack: *mut u64,
    cpu: *mut i64,
) -> i32 {
    let case = CASE.load(Ordering::Relaxed);
    let user = [8192, if case == 2 { -1 } else { 1024 }, 7168, 4096, 2048];
    let kernel = [4096, 2048, 2048, 1024, 3072];
    let task_stack = [2048, if case == 3 { 4096 } else { 768 }];
    let cpu_time = [
        61,
        if case == 4 {
            1_000_000_000
        } else {
            250_000_000
        },
        if case == 7 { -1 } else { 84 },
        if case == 8 {
            1_000_000_000
        } else {
            500_000_000
        },
    ];
    // SAFETY: the included private Rust wrapper supplies exactly these four
    // writable arrays; no fixture pointer escapes the synchronous call.
    unsafe {
        std::ptr::copy_nonoverlapping(user.as_ptr(), heap, 5);
        std::ptr::copy_nonoverlapping(kernel.as_ptr(), kernel_heap, 5);
        std::ptr::copy_nonoverlapping(task_stack.as_ptr(), stack, 2);
        std::ptr::copy_nonoverlapping(cpu_time.as_ptr(), cpu, 4);
    }
    match case {
        1 => 0, // The unreported fields contain data, but are unavailable.
        5 => -1,
        6 => 8, // Unknown status must not silently look like success.
        _ => 7,
    }
}

#[test]
fn distinguishes_valid_unavailable_and_invalid_native_observations() {
    CASE.store(0, Ordering::Relaxed);
    let value = native::snapshot().unwrap();
    assert_eq!(value.heap.total_bytes, 8192);
    assert_eq!(value.heap.used_bytes, 1024);
    assert_eq!(value.heap.free_bytes, 7168);
    assert_eq!(value.heap.largest_free_block_bytes, 4096);
    assert_eq!(value.heap.peak_used_bytes, 2048);
    assert_eq!(value.kernel_heap.unwrap().used_bytes, 2048);
    assert_eq!(value.stack.unwrap().reserved_bytes, 2048);
    assert_eq!(value.stack.unwrap().used_high_water_bytes, 768);
    // Values beyond one hardware counter wrap must survive translation.
    assert_eq!(
        value.task_cpu.unwrap().run_time,
        Duration::from_millis(61_250)
    );
    assert_eq!(
        value.task_cpu.unwrap().sampled_at,
        Duration::from_millis(84_500)
    );

    CASE.store(1, Ordering::Relaxed);
    let value = native::snapshot().unwrap();
    assert_eq!(value.kernel_heap, None);
    assert_eq!(value.stack, None);
    assert_eq!(value.task_cpu, None);

    for case in 2..=8 {
        CASE.store(case, Ordering::Relaxed);
        assert_eq!(native::snapshot(), Err(Error::Io), "case {case}");
    }
}
