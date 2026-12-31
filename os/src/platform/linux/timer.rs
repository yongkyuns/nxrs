#![allow(unsafe_code)]
use std::{fs::File, io, os::fd::FromRawFd};

pub(crate) use crate::timerfd::Timer;

pub(crate) fn start(milliseconds: i32) -> io::Result<Timer> {
    // SAFETY: CLOCK_MONOTONIC and TFD_CLOEXEC are valid Linux timerfd options.
    let fd = unsafe { libc::timerfd_create(libc::CLOCK_MONOTONIC, libc::TFD_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a successful creation transfers ownership of the new fd.
    let file = unsafe { File::from_raw_fd(fd) };
    let period = libc::timespec {
        tv_sec: (milliseconds / 1000).into(),
        tv_nsec: ((milliseconds % 1000) * 1_000_000).into(),
    };
    let spec = libc::itimerspec {
        it_interval: period,
        it_value: period,
    };
    // SAFETY: the descriptor is owned and spec is borrowed only for this call.
    if unsafe { libc::timerfd_settime(fd, 0, &spec, std::ptr::null_mut()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Timer(file))
}
