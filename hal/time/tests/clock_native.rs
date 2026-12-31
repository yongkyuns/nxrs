//! Exercise the direct Rust clock call with a fake POSIX symbol.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::sync::Mutex;
pub use time::{Capabilities, Error};

#[path = "../src/platform/nuttx/ffi/clock.rs"]
mod native;

type ClockCall = (libc::clockid_t, i64, libc::c_long);
static STATE: Mutex<(i32, Option<ClockCall>)> = Mutex::new((0, None));

#[unsafe(no_mangle)]
unsafe extern "C" fn clock_settime(
    clock: libc::clockid_t,
    value: *const libc::timespec,
) -> libc::c_int {
    let value = unsafe { &*value };
    let mut state = STATE.lock().unwrap();
    state.1 = Some((clock, value.tv_sec, value.tv_nsec));
    #[cfg(target_os = "macos")]
    unsafe {
        *libc::__error() = state.0;
    }
    #[cfg(target_os = "linux")]
    unsafe {
        *libc::__errno_location() = state.0;
    }
    if state.0 == 0 {
        0
    } else {
        -1
    }
}

#[test]
fn direct_clock_call_preserves_nanoseconds_and_errno() {
    use time::Error;
    assert_eq!(native::capabilities(), Err(Error::Unsupported));
    assert_eq!(native::adjust(false, 0, 0), Err(Error::Unsupported));
    assert_eq!(native::set(-2, 876_543_211), Ok(()));
    assert_eq!(
        STATE.lock().unwrap().1,
        Some((libc::CLOCK_REALTIME, -2, 876_543_211))
    );
    for (errno, error) in [
        (libc::ENOSYS, Error::Unsupported),
        (libc::ENOTSUP, Error::Unsupported),
        (libc::EINVAL, Error::OutOfRange),
        (libc::ERANGE, Error::OutOfRange),
        (libc::EOVERFLOW, Error::OutOfRange),
        (libc::EIO, Error::Io),
    ] {
        STATE.lock().unwrap().0 = errno;
        assert_eq!(native::set(0, 0), Err(error));
    }
}
