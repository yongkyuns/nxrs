//! Harness-only Rust app. No pipeline code is imported into this control.
use std::ffi::c_char;

#[repr(C)]
pub struct BenchCase {
    id: u32,
    product: u32,
    horizon: u32,
    max_bytes: u32,
    acquisition: u32,
    busy_polls: u32,
    cancel_after_tx: u32,
    cache_fault: u32,
    fail_allocation: u32,
    fresh_error_ms: u32,
    fresh_utc_ms: i64,
    fresh_observed_us: u64,
    format: [u8; 4],
    reserved: u32,
    cache_path: *const c_char,
    temporary_path: *const c_char,
}

#[repr(C)]
pub struct BenchReport {
    result: u32,
    quarantined: u32,
    cache_saved: u32,
    state_bytes: u32,
    request_started_us: u64,
    received_us: u64,
    initial_at_us: u64,
    initial_transport_us: u64,
}

unsafe extern "C" {
    fn bench_main(
        run: unsafe extern "C" fn(*const BenchCase, *mut BenchReport) -> i32,
        layout: unsafe extern "C" fn(*mut u32),
    ) -> i32;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn aiding_run(_: *const BenchCase, report: *mut BenchReport) -> i32 {
    // SAFETY: the runner supplies one aligned writable report for this call.
    unsafe {
        report.write_bytes(0, 1);
        (*report).result = 9; // RESULT_BASELINE
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn aiding_layout(out: *mut u32) {
    let layout = [
        std::mem::size_of::<BenchCase>() as u32,
        std::mem::align_of::<BenchCase>() as u32,
        std::mem::size_of::<BenchReport>() as u32,
        std::mem::align_of::<BenchReport>() as u32,
        std::mem::offset_of!(BenchCase, fresh_utc_ms) as u32,
        std::mem::offset_of!(BenchCase, cache_path) as u32,
        std::mem::offset_of!(BenchReport, request_started_us) as u32,
        std::mem::offset_of!(BenchReport, initial_transport_us) as u32,
    ];
    // SAFETY: the synchronous common runner supplies eight writable u32s.
    unsafe { std::ptr::copy_nonoverlapping(layout.as_ptr(), out, layout.len()) };
}

fn main() -> std::process::ExitCode {
    // SAFETY: same synchronous runner and startup path as the full Rust app.
    std::process::ExitCode::from(unsafe { bench_main(aiding_run, aiding_layout) } as u8)
}
