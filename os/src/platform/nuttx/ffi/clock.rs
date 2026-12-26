use crate::clock::{Capabilities, Error};
use std::io;

unsafe extern "C" {
    fn time_control_capabilities(slew_rate_ppm: *mut u32) -> i32;
    // NuttX libc declares clock_gettime but does not yet declare clock_settime.
    fn clock_settime(clock: libc::clockid_t, value: *const libc::timespec) -> libc::c_int;
}

pub(crate) fn capabilities() -> Result<Capabilities, Error> {
    let mut rate = 0;
    // SAFETY: the initialized output is valid throughout the synchronous call.
    match unsafe { time_control_capabilities(&mut rate) } {
        0 => Ok(Capabilities {
            slew_rate_ppm: (rate != 0).then_some(rate),
        }),
        1 => Err(Error::Unsupported),
        _ => Err(Error::Io),
    }
}

pub(crate) fn set(seconds: i64, nanoseconds: u32) -> Result<(), Error> {
    let value = libc::timespec {
        tv_sec: seconds,
        tv_nsec: nanoseconds as libc::c_long,
    };
    // SAFETY: the target ABI check qualifies the libc layout and clock ID.
    // The call borrows the initialized timespec for its duration only.
    result(unsafe { clock_settime(libc::CLOCK_REALTIME, &value) })
}

#[cfg(all(os_clock_slew, target_pointer_width = "32"))]
pub(crate) fn adjust(replace: bool, seconds: i64, microseconds: i32) -> Result<(i64, i32), Error> {
    let delta = libc::timeval {
        tv_sec: seconds,
        tv_usec: microseconds,
    };
    let mut previous = libc::timeval {
        tv_sec: 0,
        tv_usec: 0,
    };
    let requested = if replace { &delta } else { std::ptr::null() };
    // SAFETY: the admitted 32-bit timeval ABI is checked against target headers.
    // Both values are initialized, distinct and live for this call only.
    result(unsafe { libc::adjtime(requested, &mut previous) })?;
    Ok((previous.tv_sec, previous.tv_usec))
}

#[cfg(all(os_clock_slew, not(target_pointer_width = "32")))]
pub(crate) fn adjust(replace: bool, seconds: i64, microseconds: i32) -> Result<(i64, i32), Error> {
    unsafe extern "C" {
        fn time_adjust_realtime(
            replace: bool,
            seconds: i64,
            micros: i32,
            previous_seconds: *mut i64,
            previous_micros: *mut i32,
        ) -> i32;
    }
    let (mut previous_seconds, mut previous_micros) = (0, 0);
    // SAFETY: the NuttX native timeval has a wider tv_usec on LP64.
    // The header-aware shim copies the native values into these scalar outputs.
    match unsafe {
        time_adjust_realtime(
            replace,
            seconds,
            microseconds,
            &mut previous_seconds,
            &mut previous_micros,
        )
    } {
        0 => Ok((previous_seconds, previous_micros)),
        1 => Err(Error::Unsupported),
        2 => Err(Error::OutOfRange),
        _ => Err(Error::Io),
    }
}

#[cfg(not(os_clock_slew))]
pub(crate) fn adjust(_: bool, _: i64, _: i32) -> Result<(i64, i32), Error> {
    Err(Error::Unsupported)
}

fn result(status: libc::c_int) -> Result<(), Error> {
    if status == 0 {
        return Ok(());
    }
    Err(match io::Error::last_os_error().raw_os_error() {
        Some(libc::ENOSYS | libc::ENOTSUP) => Error::Unsupported,
        Some(libc::EINVAL | libc::ERANGE | libc::EOVERFLOW) => Error::OutOfRange,
        _ => Error::Io,
    })
}
