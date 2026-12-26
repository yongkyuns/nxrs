use std::{ffi::CStr, io, os::raw::c_char, path::Path};

unsafe extern "C" {
    fn syslog_admit() -> i32;
    fn syslog_device_path() -> *const c_char;
    fn syslog_submit(bytes: *const u8, len: usize) -> isize;
}

pub(super) fn admit() -> io::Result<()> {
    // SAFETY: this target-header check reads only compile-time configuration.
    if unsafe { syslog_admit() } < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub(super) fn path() -> io::Result<&'static Path> {
    // SAFETY: the admitted adapter returns its static, NUL-terminated native
    // CONFIG_SYSLOG_DEVPATH string; no allocation or borrowed caller data.
    let pointer = unsafe { syslog_device_path() };
    if pointer.is_null() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let path = unsafe { CStr::from_ptr(pointer) }
        .to_str()
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    Ok(Path::new(path))
}

pub(super) fn write(bytes: &[u8]) -> io::Result<()> {
    // SAFETY: the live byte span is borrowed only for this synchronous native
    // call. The adapter translates NuttX negative errno to the libc convention.
    let written = unsafe { syslog_submit(bytes.as_ptr(), bytes.len()) };
    if written < 0 {
        Err(io::Error::last_os_error())
    } else if written as usize != bytes.len() {
        Err(io::ErrorKind::WriteZero.into())
    } else {
        Ok(())
    }
}
