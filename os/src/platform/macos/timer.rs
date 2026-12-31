#![allow(unsafe_code)]
use std::{
    fs::File,
    io,
    mem::MaybeUninit,
    os::fd::{AsRawFd, FromRawFd},
};

pub(crate) struct Timer(File);

pub(crate) fn start(milliseconds: i32) -> io::Result<Timer> {
    // SAFETY: kqueue creates a new kernel event queue.
    let fd = unsafe { libc::kqueue() };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the successful call transfers ownership of the new fd.
    let file = unsafe { File::from_raw_fd(fd) };
    // SAFETY: fd is live and F_SETFD takes an integer argument.
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: kevent has integer and nullable pointer fields.
    let mut change: libc::kevent = unsafe { std::mem::zeroed() };
    change.ident = 1;
    change.filter = libc::EVFILT_TIMER;
    change.flags = libc::EV_ADD | libc::EV_ENABLE;
    change.data = milliseconds as libc::intptr_t;
    // SAFETY: the initialized change is borrowed only for registration.
    if unsafe { libc::kevent(fd, &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Timer(file))
}

impl Timer {
    pub(crate) fn wait(&mut self) -> io::Result<()> {
        let mut event = MaybeUninit::<libc::kevent>::uninit();
        loop {
            // SAFETY: the live kqueue owns one timer and event provides space
            // for one result. A null timeout waits indefinitely.
            let result = unsafe {
                libc::kevent(
                    self.0.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    event.as_mut_ptr(),
                    1,
                    std::ptr::null(),
                )
            };
            if result == 1 {
                // SAFETY: kevent initialized exactly one result.
                let event = unsafe { event.assume_init() };
                if event.flags & libc::EV_ERROR != 0 {
                    return Err(io::Error::from_raw_os_error(event.data as i32));
                }
                return Ok(());
            }
            if result == 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
}
