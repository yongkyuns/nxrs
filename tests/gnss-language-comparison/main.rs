//! Full isolated Rust app. The C runner supplies observations, never policy.
mod pipeline;

unsafe extern "C" {
    fn bench_main() -> i32;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn aiding_layout(out: *mut u32) {
    use pipeline::{BenchCase, BenchReport};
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
    // SAFETY: this synchronous fixture joins no workers and retains no callback
    // after returning. Its status is zero or one, as checked by the runner.
    std::process::ExitCode::from(unsafe { bench_main() } as u8)
}
