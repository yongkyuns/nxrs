//! Camera data and device contract; no implementation dependencies.
#![forbid(unsafe_code)]

/// Failures reported by this capability's providers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceError {
    /// The requested device or operation is unsupported by the selected profile.
    Unsupported,
    /// The resource is already acquired or an incompatible operation is active.
    Busy,
    /// The operation or source progress exceeded its allowed deadline.
    Timeout,
    /// The device or bounded storage cannot accept additional data.
    Full,
    /// Native device access or cleanup failed.
    Io,
    /// The device returned invalid data or the requested settings are invalid.
    InvalidData,
}

/// Image encoding of the captured bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    /// One grayscale byte per pixel.
    Gray8,
    /// Packed RGB565, least-significant byte first, with no row padding.
    Rgb565,
    /// Packed full-range BT.601 Y0 Cb Y1 Cr, with even row width.
    Yuyv,
    /// Variable-length JPEG-encoded image.
    Jpeg,
}

/// Normalized JPEG quality: 1 is lowest quality, 100 is highest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JpegQuality(u8);

impl JpegQuality {
    /// Validate JPEG quality in the inclusive range 1–100.
    pub const fn new(value: u8) -> Result<Self, DeviceError> {
        if value >= 1 && value <= 100 {
            Ok(Self(value))
        } else {
            Err(DeviceError::InvalidData)
        }
    }

    /// Return the normalized quality value.
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// Frame dimensions and byte encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    /// Image width in pixels.
    pub width: u16,
    /// Image height in pixels.
    pub height: u16,
    /// Encoding of bytes in the frame.
    pub pixels: PixelFormat,
}

impl Format {
    /// Raw formats have exact lengths. JPEG is variable-length.
    pub fn raw_len(self) -> Option<usize> {
        let pixels = usize::from(self.width).checked_mul(usize::from(self.height))?;
        match self.pixels {
            PixelFormat::Gray8 => Some(pixels),
            PixelFormat::Rgb565 => pixels.checked_mul(2),
            PixelFormat::Yuyv if self.width.is_multiple_of(2) => pixels.checked_mul(2),
            PixelFormat::Yuyv => None,
            PixelFormat::Jpeg => None,
        }
    }

    /// Test whether a nonempty frame with these dimensions can use the supplied capacity. JPEG
    /// length is variable.
    pub fn fits(self, capacity: usize) -> bool {
        if self.width == 0 || self.height == 0 || capacity == 0 {
            return false;
        }
        match self.pixels {
            PixelFormat::Jpeg => true,
            _ => self.raw_len().is_some_and(|len| len <= capacity),
        }
    }

    /// Check nonzero JPEG length or exact packed raw-frame length for this format.
    pub fn accepts_len(self, len: usize) -> bool {
        self.width != 0
            && self.height != 0
            && match self.pixels {
                PixelFormat::Jpeg => len > 0,
                _ => self.raw_len() == Some(len),
            }
    }
}

/// Metadata describes actual bytes, not merely the requested configuration.
/// Timestamps use the owner-selected monotonic millisecond domain.
/// The source contract defines whether they describe acquisition or observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capture {
    /// Actual captured image format.
    pub format: Format,
    /// Number of valid bytes in the capture buffer.
    pub len: usize,
    /// Timestamp in the owner's monotonic millisecond domain.
    pub timestamp_ms: u64,
}

/// Borrowed complete frame with capture metadata and stream sequence.
#[derive(Clone, Copy, Debug)]
pub struct Frame<'a> {
    /// Frame sequence within the capture stream.
    pub sequence: u64,
    /// Format, byte count and timestamp of the completed capture.
    pub capture: Capture,
    /// Borrowed valid bytes of the captured image.
    pub bytes: &'a [u8],
}

/// Choose whether completed frames are delivered in order or superseded by
/// newer ready frames. The latter is useful for latency-sensitive live video.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FrameSelection {
    /// Deliver completed frames in order.
    #[default]
    Ordered,
    /// Select the latest ready frame and permit older completed frames to be skipped.
    LatestReady,
}

/// Calls must be bounded. poll_frame must not wait for a future frame.
/// A blocking platform driver belongs behind a worker/timeout adapter, not
/// on a browser event loop. No async executor is required by this contract.
pub trait Camera {
    /// Configure before start. Providers may decline latest-ready selection.
    fn set_frame_selection(&mut self, selection: FrameSelection) -> Result<(), DeviceError> {
        match selection {
            FrameSelection::Ordered => Ok(()),
            FrameSelection::LatestReady => Err(DeviceError::Unsupported),
        }
    }

    /// Completed frames intentionally superseded since start.
    fn superseded_frames(&self) -> Option<u64> {
        None
    }

    /// Request JPEG quality before starting capture. Providers without a quality
    /// control return Unsupported; an active provider may return Busy.
    fn set_jpeg_quality(&mut self, _: JpegQuality) -> Result<(), DeviceError> {
        Err(DeviceError::Unsupported)
    }

    /// Ok reports the negotiated format. On error, attempt cleanup; if cleanup
    /// also fails, retain ownership so the caller can retry stop().
    fn start(&mut self, requested: Format) -> Result<Format, DeviceError>;

    /// None means no frame is ready. The adapter may change destination even
    /// on None/Err; the service must not expose that staging buffer.
    fn poll_frame(
        &mut self,
        now_ms: u64,
        destination: &mut [u8],
    ) -> Result<Option<Capture>, DeviceError>;

    /// Borrow a completed frame directly from provider-owned storage.
    /// Implementations hold that buffer until the next poll or stop; the
    /// caller cannot retain the view across another mutable camera call.
    /// Providers without a borrowed-frame path return Unsupported.
    fn poll_frame_ref(&mut self, _: u64) -> Result<Option<(Capture, &[u8])>, DeviceError> {
        Err(DeviceError::Unsupported)
    }

    /// When the provider converted the last successful capture, borrow its
    /// original pixels. The view is valid until the next mutable call.
    /// A borrowed-frame provider may also return its currently retained frame.
    /// Other native-format providers return None; the published frame is the source.
    fn source_frame(&self) -> Option<(Capture, &[u8])> {
        None
    }

    /// Earliest owner-clock millisecond at which another poll may make useful
    /// progress. A returned deadline is advisory for scheduling: the owner may
    /// poll later, and an implementation must still validate the supplied
    /// timestamp in poll_frame().
    ///
    /// None means the device has no time-based retry to advertise. A live
    /// event/interrupt-backed provider can therefore wake its owner through a
    /// separate readiness path instead of forcing periodic polling. Existing
    /// polling-only providers may leave this unimplemented until they expose a
    /// meaningful retry contract.
    fn next_poll_at_ms(&self) -> Option<u64> {
        None
    }

    /// Driver-flagged corrupt frames discarded since the last successful start.
    /// This excludes frames missed by the sensor or skipped by a slow consumer.
    /// None means this provider does not expose that measurement.
    fn discarded_frames(&self) -> Option<u64> {
        None
    }

    /// Success stops capture and releases streaming resources. A configured
    /// camera remains acquired so the same handle can start again. On failure
    /// capture may still be active; retain the handle and retry. Implementations
    /// must support that retry. Dropping the handle releases ownership after
    /// safe cleanup; if DMA cannot be stopped, ownership and buffers remain
    /// reserved until reboot.
    fn stop(&mut self) -> Result<(), DeviceError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jpeg_quality_validates_normalized_range() {
        for value in 1..=100 {
            assert_eq!(JpegQuality::new(value).unwrap().get(), value);
        }
        for value in [0, 101, u8::MAX] {
            assert_eq!(JpegQuality::new(value), Err(DeviceError::InvalidData));
        }
    }
}
