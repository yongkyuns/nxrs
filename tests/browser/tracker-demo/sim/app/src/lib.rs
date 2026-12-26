unsafe extern "C" {
    fn host_trace(text: *const u8);
}
#[unsafe(no_mangle)]
pub extern "C" fn rust_probe() -> i32 {
    unsafe {
        host_trace(c"MOTION_TRACKER start".as_ptr().cast());
    }
    let args = ["--interval-ms", "500", "--frames", "4299", "--map-zoom", "16"]
        .into_iter()
        .map(str::to_owned);
    let result = nxrs_motion_tracker::run(args);
    let success = result == std::process::ExitCode::SUCCESS;
    unsafe {
        host_trace(
            if success {
                c"MOTION_TRACKER complete ok=1"
            } else {
                c"MOTION_TRACKER complete ok=0"
            }
            .as_ptr()
            .cast(),
        );
    }
    if success { 0 } else { 1 }
}
