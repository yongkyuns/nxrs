use std::ffi::{c_int, c_void};

// NuttX's SIGEV_THREAD callback receives the native signal-value union.
#[repr(C)]
pub(super) union SignalValue {
    pub(super) pointer: *mut c_void,
    pub(super) integer: c_int,
}

unsafe extern "C" {
    pub(super) fn timer_create_callback(
        context: *mut c_void,
        callback: unsafe extern "C" fn(SignalValue),
        handle: *mut *mut c_void,
    ) -> c_int;
    pub(super) fn timer_configure(handle: *mut c_void, delay_ms: i32, repeat_ms: i32) -> c_int;
    pub(super) fn timer_destroy(handle: *mut c_void) -> c_int;
}
