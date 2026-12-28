use crate::storage::Space;
use std::{io, os::windows::ffi::OsStrExt, path::Path};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

#[allow(unsafe_code)]
pub fn space(path: &Path) -> io::Result<Space> {
    let mut path: Vec<u16> = path.as_os_str().encode_wide().collect();
    if path.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    path.push(0);
    let mut available = 0;
    let mut total = 0;
    // SAFETY: the path is terminated, both outputs are live, and the unused
    // total-free output is optional.
    if unsafe {
        GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut available,
            &mut total,
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(Space { available, total })
}
