use crate::clock::{Capabilities, Error};
use std::io;

pub(crate) fn capabilities() -> Result<Capabilities, Error> {
    if !cfg!(os_clock_available) {
        return Err(Error::Unsupported);
    }
    Ok(Capabilities {
        slew_rate_ppm: cfg!(os_clock_slew).then_some(500),
    })
}

pub(crate) fn set(seconds: i64, nanoseconds: u32) -> Result<(), Error> {
    let value = libc::timespec {
        tv_sec: seconds,
        tv_nsec: nanoseconds as libc::c_long,
    };
    // SAFETY: the target ABI check qualifies the libc layout and clock ID.
    // The call borrows the initialized timespec for its duration only.
    result(unsafe { libc::clock_settime(libc::CLOCK_REALTIME, &value) })
}

#[cfg(os_clock_slew)]
pub(crate) fn adjust(replace: bool, seconds: i64, microseconds: i32) -> Result<(i64, i32), Error> {
    let delta = libc::timeval {
        tv_sec: seconds,
        tv_usec: microseconds as libc::c_long,
    };
    let mut previous = libc::timeval {
        tv_sec: 0,
        tv_usec: 0,
    };
    let requested = if replace { &delta } else { std::ptr::null() };
    // SAFETY: the libc timeval layout is checked against target headers.
    // Both values are initialized, distinct and live for this call only.
    result(unsafe { libc::adjtime(requested, &mut previous) })?;
    let micros = i32::try_from(previous.tv_usec).map_err(|_| Error::Io)?;
    Ok((previous.tv_sec, micros))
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
