use crate::Space;
use std::{ffi::CString, io, mem::MaybeUninit, os::unix::ffi::OsStrExt, path::Path};

// statvfs counters use different integer widths on the supported targets.
/// Read available and total capacity for the filesystem containing the path.
#[allow(unsafe_code, clippy::unnecessary_cast)]
pub fn space(path: &Path) -> io::Result<Space> {
    let path =
        CString::new(path.as_os_str().as_bytes()).map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut info = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the path is terminated and the output is sized for the POSIX ABI.
    if unsafe { libc::statvfs(path.as_ptr(), info.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let info = unsafe { info.assume_init() };
    let unit = info.f_frsize as u64;
    Ok(Space {
        available: (info.f_bavail as u64).saturating_mul(unit),
        total: (info.f_blocks as u64).saturating_mul(unit),
    })
}
