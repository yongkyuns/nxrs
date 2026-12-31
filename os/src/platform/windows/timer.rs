#![allow(unsafe_code)]
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
};
use windows_sys::Win32::{
    Foundation::{WAIT_FAILED, WAIT_OBJECT_0},
    System::Threading::{CreateWaitableTimerW, INFINITE, SetWaitableTimer, WaitForSingleObject},
};

pub(crate) struct Timer(OwnedHandle);

pub(crate) fn start(milliseconds: i32) -> io::Result<Timer> {
    // SAFETY: null attributes/name create a private synchronization timer.
    let raw = unsafe { CreateWaitableTimerW(std::ptr::null(), 0, std::ptr::null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the successful call transfers ownership of a new handle.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let due = -i64::from(milliseconds) * 10_000;
    // SAFETY: the handle is live, due is initialized, and there is no callback.
    if unsafe { SetWaitableTimer(raw, &due, milliseconds, None, std::ptr::null(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Timer(handle))
}

impl Timer {
    pub(crate) fn wait(&mut self) -> io::Result<()> {
        // SAFETY: the exclusive owner holds a live waitable timer handle.
        match unsafe { WaitForSingleObject(self.0.as_raw_handle(), INFINITE) } {
            WAIT_OBJECT_0 => Ok(()),
            WAIT_FAILED => Err(io::Error::last_os_error()),
            _ => Err(io::ErrorKind::Other.into()),
        }
    }
}
