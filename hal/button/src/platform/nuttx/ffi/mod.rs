use crate::Error;
use std::ffi::c_int;

unsafe extern "C" {
    fn button_supported(fd: c_int, supported: *mut u32) -> c_int;
    fn button_select(fd: c_int, mask: u32) -> c_int;
}

pub(super) fn supported(fd: c_int) -> Result<u32, Error> {
    let mut mask = 0;
    if unsafe { button_supported(fd, &mut mask) } != 0 {
        return Err(Error::Io);
    }
    Ok(mask)
}

pub(super) fn select(fd: c_int, mask: u32) -> Result<(), Error> {
    if unsafe { button_select(fd, mask) } != 0 {
        return Err(Error::Io);
    }
    Ok(())
}
