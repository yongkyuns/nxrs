//! Synchronous RGB565 output to a profile-selected display.
#![deny(unsafe_code)]

/// Dimensions of a display or drawable region.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Size {
    /// Image width in pixels.
    pub width: u16,
    /// Image height in pixels.
    pub height: u16,
}

/// Rectangle in display coordinates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    /// Horizontal coordinate in pixels.
    pub x: u16,
    /// Vertical coordinate in pixels.
    pub y: u16,
    /// Width and height of the rectangle in pixels.
    pub size: Size,
}

/// Display resource, drawing or native I/O failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// The requested device or operation is unsupported by the selected profile.
    Unsupported,
    /// The resource is already acquired or an incompatible operation is active.
    Busy,
    /// The requested rectangle lies outside the display or is empty.
    InvalidRegion,
    /// The supplied pixel count does not match the rectangle.
    InvalidPixelCount,
    /// Native device access or cleanup failed.
    Io,
}

/// The permanent identity of the configured display. Names and aliases share
/// this object; opening it acquires exclusive control until the handle drops.
pub trait Device: ownership::Sealed + Sync {
    /// Return the canonical profile device ID.
    fn id(&self) -> &'static str;
    /// Acquire exclusive display access until the handle is released.
    fn open(&'static self) -> Result<impl Display + Send + 'static, Error>;
}

/// Exclusive display owner within Nxrs. Dropping it leaves the last image visible.
pub trait Display {
    /// Return the logical display dimensions in pixels.
    fn size(&self) -> Size;

    /// Draw a packed, nonempty rectangle of row-major RGB565 words.
    ///
    /// The pixel count must exactly match the area. The transfer completes
    /// before returning. An I/O failure may leave a partial update.
    fn draw(&mut self, area: Rect, pixels: &[u16]) -> Result<(), Error>;

    /// Draw from a reusable scratch buffer. Its contents may change, including
    /// after an error. The caller can reuse its storage as soon as this returns.
    fn draw_strip(&mut self, area: Rect, pixels: &mut [u16]) -> Result<(), Error> {
        self.draw(area, pixels)
    }
}

#[allow(dead_code, reason = "Unbound profiles do not acquire devices.")]
mod ownership;
pub use ownership::construction;
mod platform;
/// Open the configured display, sharing ownership with named device access.
pub use platform::open;

pub mod graphics;

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_accessors_share_one_permanent_device() {
        let primary = construction::primary();
        assert_eq!(primary.id(), "display");
        assert!(std::ptr::eq(primary, construction::devices::display()));
        assert!(std::ptr::eq(
            primary,
            construction::devices::primary_display()
        ));
    }

    #[cfg(not(platform = "nuttx"))]
    #[test]
    fn unconfigured_named_and_default_opens_are_unavailable() {
        assert!(matches!(open(), Err(Error::Unsupported)));
        assert!(matches!(
            construction::primary().open(),
            Err(Error::Unsupported)
        ));
    }
}
