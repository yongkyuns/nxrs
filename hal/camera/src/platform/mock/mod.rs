//! Explicit scripted camera for host/WASM tests, not physical-device support.
#![forbid(unsafe_code)]
use crate::{Camera, Capture, DeviceError, Format, PixelFormat};

#[cfg(feature = "software-jpeg")]
pub(crate) use jpeg_encoder::DefaultOperations as JpegOperations;
use alloc::collections::VecDeque;

/// Frame format produced by the default mock camera.
pub const FORMAT: Format = Format {
    width: 2,
    height: 2,
    pixels: PixelFormat::Gray8,
};

/// Scripted acquisition result supplied by the test fixture.
#[derive(Clone, Copy, Debug)]
pub enum CameraAction {
    /// Publish a frame filled with the supplied byte value.
    Frame(u8),
    /// Return without a completed frame.
    Pending,
    /// Fail the capture operation with the supplied device error.
    Fail(DeviceError),
    /// Return supplied potentially invalid metadata for validation tests.
    Malformed(Capture),
}

/// Injectable scripted camera used by explicit mock fixtures.
pub struct MockCamera {
    /// Pending scripted results consumed by capture polling.
    pub actions: VecDeque<CameraAction>,
    /// Override the applied image format returned at start.
    pub negotiated: Option<Format>,
    /// Number of upcoming start attempts that should fail.
    pub start_failures: usize,
    /// Number of upcoming stop attempts that should report Busy.
    pub stop_failures: usize,
    /// Total start calls.
    pub starts: usize,
    /// Total stop calls.
    pub stops: usize,
    /// Total capture poll calls.
    pub polls: usize,
    /// Whether mock capture is currently active.
    pub active: bool,
    actual: Format,
    // Explicit scripted fixtures remain independent of the configured camera.
    lease: Option<Lease>,
}

struct Lease;

impl Drop for Lease {
    fn drop(&mut self) {
        crate::ownership::release();
    }
}

impl MockCamera {
    /// Create an independent camera from a sequence of scripted capture results.
    pub fn new(actions: impl IntoIterator<Item = CameraAction>) -> Self {
        Self {
            actions: actions.into_iter().collect(),
            negotiated: None,
            start_failures: 0,
            stop_failures: 0,
            starts: 0,
            stops: 0,
            polls: 0,
            active: false,
            actual: FORMAT,
            lease: None,
        }
    }
}

impl Camera for MockCamera {
    fn start(&mut self, requested: Format) -> Result<Format, DeviceError> {
        self.starts += 1;
        if self.active {
            return Err(DeviceError::Busy);
        }
        if self.start_failures > 0 {
            self.start_failures -= 1;
            return Err(DeviceError::Io);
        }
        self.actual = self.negotiated.unwrap_or(requested);
        self.active = true;
        Ok(self.actual)
    }

    fn poll_frame(
        &mut self,
        now_ms: u64,
        bytes: &mut [u8],
    ) -> Result<Option<Capture>, DeviceError> {
        self.polls += 1;
        if !self.active {
            return Err(DeviceError::Io);
        }
        // Intentionally damage staging even when capture fails or is pending.
        bytes.fill(0xee);
        match self.actions.pop_front().unwrap_or(CameraAction::Pending) {
            CameraAction::Frame(value) => {
                let len = self.actual.raw_len().unwrap_or(4);
                let written = len.min(bytes.len());
                bytes[..written].fill(value);
                Ok(Some(Capture {
                    format: self.actual,
                    len,
                    timestamp_ms: now_ms,
                }))
            }
            CameraAction::Pending => Ok(None),
            CameraAction::Fail(error) => Err(error),
            CameraAction::Malformed(capture) => Ok(Some(capture)),
        }
    }

    fn stop(&mut self) -> Result<(), DeviceError> {
        self.stops += 1;
        if self.stop_failures > 0 {
            self.stop_failures -= 1;
            return Err(DeviceError::Busy);
        }
        self.active = false;
        Ok(())
    }
}

/// Acquire the configured mock camera instance.
pub fn open() -> Result<impl crate::Camera, crate::DeviceError> {
    crate::ownership::acquire()?;
    let mut camera = MockCamera::new([]);
    camera.lease = Some(Lease);
    Ok(camera)
}
