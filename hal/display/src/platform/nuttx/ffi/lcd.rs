use crate::{Error, Rect, Size};
use std::{
    ffi::c_int,
    os::fd::{AsRawFd, BorrowedFd},
};

unsafe extern "C" {
    fn display_lcd_info(fd: c_int, width: *mut u16, height: *mut u16, rgb565: *mut u8) -> c_int;
    fn display_lcd_power_on(fd: c_int) -> c_int;
    fn display_lcd_draw(
        fd: c_int,
        x: u16,
        y: u16,
        end_x: u16,
        end_y: u16,
        stride: u16,
        pixels: *const u16,
    ) -> c_int;
}

pub(super) fn info(fd: BorrowedFd<'_>) -> Result<Size, Error> {
    let mut size = Size {
        width: 0,
        height: 0,
    };
    let mut rgb565 = 0;
    // SAFETY: Native ioctl writes to live output fields, with no retained pointers.
    if unsafe {
        display_lcd_info(
            fd.as_raw_fd(),
            &mut size.width,
            &mut size.height,
            &mut rgb565,
        )
    } != 0
    {
        return Err(Error::Io);
    }
    if rgb565 == 0 || size.width == 0 || size.height == 0 {
        return Err(Error::Unsupported);
    }
    Ok(size)
}

pub(super) fn power_on(fd: BorrowedFd<'_>) -> Result<(), Error> {
    // SAFETY: The descriptor remains valid through the scalar ioctl.
    if unsafe { display_lcd_power_on(fd.as_raw_fd()) } == 0 {
        Ok(())
    } else {
        Err(Error::Io)
    }
}

pub(super) fn draw(
    fd: BorrowedFd<'_>,
    area: Rect,
    end_x: u16,
    end_y: u16,
    stride: u16,
    pixels: &[u16],
) -> Result<(), Error> {
    // SAFETY: The owner validates the entire rectangle and packed slice. LCDDEV
    // consumes the borrowed, read-only data synchronously in native word order.
    if unsafe {
        display_lcd_draw(
            fd.as_raw_fd(),
            area.x,
            area.y,
            end_x,
            end_y,
            stride,
            pixels.as_ptr(),
        )
    } == 0
    {
        Ok(())
    } else {
        Err(Error::Io)
    }
}
