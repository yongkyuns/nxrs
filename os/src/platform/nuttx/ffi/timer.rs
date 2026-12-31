//! Native NuttX timerfd ABI.
use std::{fs::File, io, os::fd::FromRawFd};

#[repr(C)]
struct ItimerSpec {
    interval: libc::timespec,
    value: libc::timespec,
}

unsafe extern "C" {
    fn timerfd_create(clock: libc::c_int, flags: libc::c_int) -> libc::c_int;
    fn timerfd_settime(
        fd: libc::c_int,
        flags: libc::c_int,
        value: *const ItimerSpec,
        previous: *mut ItimerSpec,
    ) -> libc::c_int;
}

pub(crate) fn start(milliseconds: i32) -> io::Result<crate::timerfd::Timer> {
    // SAFETY: NuttX defines TFD_CLOEXEC as O_CLOEXEC.
    let fd = unsafe { timerfd_create(libc::CLOCK_MONOTONIC, libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a successful timerfd_create transfers ownership of a new fd.
    let file = unsafe { File::from_raw_fd(fd) };
    let period = libc::timespec {
        tv_sec: (milliseconds / 1000).into(),
        tv_nsec: ((milliseconds % 1000) * 1_000_000).into(),
    };
    let spec = ItimerSpec {
        interval: period,
        value: period,
    };
    // SAFETY: the descriptor is owned and the initialized C layout is live.
    if unsafe { timerfd_settime(fd, 0, &spec, std::ptr::null_mut()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(crate::timerfd::Timer(file))
}
