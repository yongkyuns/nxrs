use crate::{ownership::Lease, Display, Error, Rect, Size};
use std::{
    fs::{File, OpenOptions},
    os::fd::AsFd,
};

#[allow(unsafe_code)]
#[path = "ffi/lcd.rs"]
mod ffi;

struct Screen {
    file: File,
    size: Size,
    _lease: Lease,
}

/// Open the selected NuttX LCD device through its exclusive display owner.
pub fn open() -> Result<impl Display, Error> {
    let lease = Lease::acquire()?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(env!("DISPLAY_DEVICE"))
        .map_err(|_| Error::Io)?;
    let size = ffi::info(file.as_fd())?;
    ffi::power_on(file.as_fd())?;
    Ok(Screen {
        file,
        size,
        _lease: lease,
    })
}

impl Display for Screen {
    fn size(&self) -> Size {
        self.size
    }

    fn draw(&mut self, area: Rect, pixels: &[u16]) -> Result<(), Error> {
        let Size { width, height } = area.size;
        let end_x = area.x.checked_add(width).ok_or(Error::InvalidRegion)?;
        let end_y = area.y.checked_add(height).ok_or(Error::InvalidRegion)?;
        if width == 0 || height == 0 || end_x > self.size.width || end_y > self.size.height {
            return Err(Error::InvalidRegion);
        }
        let stride = width.checked_mul(2).ok_or(Error::InvalidRegion)?;
        if pixels.len() != usize::from(width) * usize::from(height) {
            return Err(Error::InvalidPixelCount);
        }
        ffi::draw(
            self.file.as_fd(),
            area,
            end_x - 1,
            end_y - 1,
            stride,
            pixels,
        )
    }
}
