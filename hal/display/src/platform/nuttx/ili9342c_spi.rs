use crate::{ownership::Lease, Display, Error, Rect, Size};
use ili9342c::{Interface, Panel};
use std::{fs::File, os::fd::AsFd};

#[allow(unsafe_code)]
#[path = "ffi/mod.rs"]
mod ffi;

const FREQUENCY_HZ: u32 = 20_000_000;

#[cfg(not(test))]
const DEVICE_PATH: &str = env!("DISPLAY_DEVICE");
#[cfg(test)]
const DEVICE_PATH: &str = "/dev/null";

struct Spi(File);

impl Interface for Spi {
    type Error = Error;

    fn write(&mut self, command: u8, data: &[u8]) -> Result<(), Error> {
        ffi::write(self.0.as_fd(), FREQUENCY_HZ, command, data)
    }
}

struct Screen {
    panel: Panel<Spi>,
    _lease: Lease,
}

/// Open and initialize the configured display.
#[inline]
pub fn open() -> Result<impl Display, Error> {
    open_path(DEVICE_PATH)
}

fn open_path(path: &str) -> Result<impl Display, Error> {
    let lease = Lease::acquire()?;
    let file = File::open(path).map_err(|_| Error::Io)?;
    let panel = Panel::initialize(Spi(file))?;
    Ok(Screen {
        panel,
        _lease: lease,
    })
}

impl Display for Screen {
    fn size(&self) -> Size {
        Size {
            width: ili9342c::WIDTH,
            height: ili9342c::HEIGHT,
        }
    }

    fn draw(&mut self, area: Rect, pixels: &[u16]) -> Result<(), Error> {
        self.panel
            .draw(area.x, area.y, area.size.width, area.size.height, pixels)
            .map_err(panel_error)
    }

    fn draw_strip(&mut self, area: Rect, pixels: &mut [u16]) -> Result<(), Error> {
        self.panel
            .draw_packed(
                area.x,
                area.y,
                area.size.width,
                area.size.height,
                ffi::panel_bytes(pixels),
            )
            .map_err(panel_error)
    }
}

fn panel_error(error: ili9342c::Error<Error>) -> Error {
    match error {
        ili9342c::Error::InvalidRegion => Error::InvalidRegion,
        ili9342c::Error::InvalidPixelCount => Error::InvalidPixelCount,
        ili9342c::Error::Transport(error) => error,
    }
}

#[cfg(all(test, not(target_os = "nuttx")))]
#[path = "tests.rs"]
mod tests;
