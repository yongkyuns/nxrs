//! Target-header atomic I2C transfer layout only; no sensor commands or conversion.
use std::{
    ffi::{c_int, c_void},
    io,
    ptr::NonNull,
};
unsafe extern "C" {
    fn i2c_controller_transfer(
        bus: *mut c_void,
        address: u8,
        frequency: u32,
        write: *const u8,
        write_len: usize,
        read: *mut u8,
        read_len: usize,
    ) -> c_int;
    fn i2c_resource_transfer(
        fd: c_int,
        address: u8,
        frequency: u32,
        write: *const u8,
        write_len: usize,
        read: *mut u8,
        read_len: usize,
    ) -> c_int;
}
pub(super) fn transfer(
    fd: c_int,
    address: u8,
    frequency: u32,
    write: &[u8],
    read: &mut [u8],
) -> io::Result<()> {
    // SAFETY: live borrowed descriptor and bounded slices for one synchronous
    // SDK ioctl. The helper never closes/retains descriptors or buffers.
    let result = unsafe {
        i2c_resource_transfer(
            fd,
            address,
            frequency,
            write.as_ptr(),
            write.len(),
            read.as_mut_ptr(),
            read.len(),
        )
    };
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub(super) fn controller_transfer(
    bus: NonNull<c_void>,
    address: u8,
    frequency: u32,
    write: &[u8],
    read: &mut [u8],
) -> Result<(), crate::Error> {
    // SAFETY: Controller retains the native master's lifetime contract and
    // the buffers live through the synchronous I2C transfer.
    let result = unsafe {
        i2c_controller_transfer(
            bus.as_ptr(),
            address,
            frequency,
            write.as_ptr(),
            write.len(),
            read.as_mut_ptr(),
            read.len(),
        )
    };
    if result < 0 {
        Err(crate::Error::Io)
    } else {
        Ok(())
    }
}
