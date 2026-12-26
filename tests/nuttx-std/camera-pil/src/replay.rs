//! Borrow recorded frames on the same source clock for each PIL target.
use camera::{Camera, Capture, DeviceError, Format, FrameSelection, PixelFormat};

pub(super) const FORMAT: Format = Format {
    width: camera::STREAM_BUDGET.width,
    height: camera::STREAM_BUDGET.height,
    pixels: PixelFormat::Yuyv,
};
pub(super) const FRAME_BYTES: usize = camera::STREAM_BUDGET.raw_bytes();
const FPS: u64 = 17;
const MAX_CACHE: usize = 5 * 1024 * 1024;
const MAX_FRAMES: usize = 68;

unsafe extern "C" {
    fn pil_clip(
        frames: *mut *const u8,
        indices: *mut *const u8,
        count: *mut u32,
        unique: *mut u32,
        width: u32,
        height: u32,
    ) -> i32;
    fn pil_epoch(epoch_ms: u64) -> u64;
    fn pil_metrics(epoch_us: u64, epoch_ms: u64, scheduled: u64, skipped: u64, borrowed: u64);
}

#[derive(Clone, Copy)]
pub(super) struct Clip<'a> {
    pub(super) pixels: &'a [u8],
    pub(super) indices: &'a [u8],
}

impl Clip<'static> {
    #[allow(dead_code, reason = "QEMU fixture embeds its frame bank")]
    pub(super) fn load() -> Result<Self, DeviceError> {
        let (mut pixels, mut indices) = (std::ptr::null(), std::ptr::null());
        let (mut count, mut unique) = (0, 0);
        // SAFETY: the native startup loader writes these outputs synchronously
        // and keeps its validated cache and index table immutable until reboot.
        let result = unsafe {
            pil_clip(
                &mut pixels,
                &mut indices,
                &mut count,
                &mut unique,
                FORMAT.width.into(),
                FORMAT.height.into(),
            )
        };
        if result != 0 {
            return Err(DeviceError::Io);
        }
        let bytes = (unique as usize)
            .checked_mul(FRAME_BYTES)
            .ok_or(DeviceError::InvalidData)?;
        if pixels.is_null()
            || indices.is_null()
            || count == 0
            || count as usize > MAX_FRAMES
            || bytes == 0
            || bytes > MAX_CACHE
        {
            return Err(DeviceError::InvalidData);
        }
        // SAFETY: validated by both the loader and these bounds. Neither slice
        // is ever mutated; all readers share immutable storage.
        let pixels = unsafe { std::slice::from_raw_parts(pixels, bytes) };
        let indices = unsafe { std::slice::from_raw_parts(indices, count as usize) };
        if indices.iter().any(|&index| u32::from(index) >= unique) {
            return Err(DeviceError::InvalidData);
        }
        Ok(Self { pixels, indices })
    }
}

pub(super) struct Replay<'a> {
    clip: Clip<'a>,
    active: bool,
    latest: bool,
    epoch: Option<(u64, u64)>,
    next_sequence: u64,
    last_poll: Option<u64>,
    held: Option<(Capture, usize)>,
    skipped: u64,
    borrowed: u64,
    measure_at: u64,
}

impl<'a> Replay<'a> {
    pub(super) fn new(clip: Clip<'a>) -> Self {
        Self {
            clip,
            active: false,
            latest: false,
            epoch: None,
            next_sequence: 0,
            last_poll: None,
            held: None,
            skipped: 0,
            borrowed: 0,
            measure_at: 0,
        }
    }

    fn ready(&mut self, now: u64) -> Result<Option<(Capture, usize)>, DeviceError> {
        if !self.active {
            return Err(DeviceError::Io);
        }
        if self.last_poll.is_some_and(|previous| now < previous) {
            return Err(DeviceError::InvalidData);
        }
        self.last_poll = Some(now);
        self.held = None;
        let (epoch, epoch_us) = *self.epoch.get_or_insert_with(|| {
            // SAFETY: synchronous clock sampling and fixture diagnostics only.
            (now, unsafe { pil_epoch(now) })
        });
        let elapsed = now - epoch;
        let scheduled = elapsed.saturating_mul(FPS) / 1000;
        if scheduled < self.next_sequence {
            return Ok(None);
        }
        let sequence = if self.latest {
            scheduled
        } else {
            self.next_sequence
        };
        self.skipped += sequence - self.next_sequence;
        self.next_sequence = sequence + 1;
        self.borrowed += 1;
        let index =
            usize::from(self.clip.indices[(sequence % self.clip.indices.len() as u64) as usize]);
        let capture = Capture {
            format: FORMAT,
            len: FRAME_BYTES,
            timestamp_ms: epoch + sequence * 1000 / FPS,
        };
        self.held = Some((capture, index));
        if elapsed >= self.measure_at {
            // SAFETY: only scalar measurements, no retained pointers or worker.
            unsafe { pil_metrics(epoch_us, epoch, scheduled + 1, self.skipped, self.borrowed) };
            self.measure_at = elapsed + 5000;
        }
        Ok(self.held)
    }
}

impl Camera for Replay<'_> {
    fn set_frame_selection(&mut self, selection: FrameSelection) -> Result<(), DeviceError> {
        if self.active {
            return Err(DeviceError::Busy);
        }
        self.latest = selection == FrameSelection::LatestReady;
        Ok(())
    }
    fn start(&mut self, requested: Format) -> Result<Format, DeviceError> {
        if self.active {
            return Err(DeviceError::Busy);
        }
        if requested != FORMAT {
            return Err(DeviceError::Unsupported);
        }
        self.active = true;
        self.epoch = None;
        self.next_sequence = 0;
        self.last_poll = None;
        self.held = None;
        self.skipped = 0;
        self.borrowed = 0;
        self.measure_at = 5000;
        Ok(FORMAT)
    }
    fn poll_frame(
        &mut self,
        now: u64,
        destination: &mut [u8],
    ) -> Result<Option<Capture>, DeviceError> {
        if destination.len() < FRAME_BYTES {
            return Err(DeviceError::Full);
        }
        let Some((capture, bytes)) = self.poll_frame_ref(now)? else {
            return Ok(None);
        };
        destination[..FRAME_BYTES].copy_from_slice(bytes);
        Ok(Some(capture))
    }
    fn poll_frame_ref(&mut self, now: u64) -> Result<Option<(Capture, &[u8])>, DeviceError> {
        self.ready(now)?;
        Ok(self.source_frame())
    }
    fn source_frame(&self) -> Option<(Capture, &[u8])> {
        let (capture, index) = self.held?;
        let offset = index * FRAME_BYTES;
        Some((capture, &self.clip.pixels[offset..offset + FRAME_BYTES]))
    }
    fn next_poll_at_ms(&self) -> Option<u64> {
        if !self.active {
            return None;
        }
        Some(self.epoch.map_or(0, |(epoch, _)| {
            epoch + (self.next_sequence * 1000).div_ceil(FPS)
        }))
    }
    fn superseded_frames(&self) -> Option<u64> {
        Some(self.skipped)
    }
    fn discarded_frames(&self) -> Option<u64> {
        Some(0)
    }
    fn stop(&mut self) -> Result<(), DeviceError> {
        self.active = false;
        self.held = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Host-only native clock and diagnostic substitutes for the fixture's
    // exact borrowing and schedule test.
    #[unsafe(no_mangle)]
    extern "C" fn pil_epoch(epoch_ms: u64) -> u64 {
        epoch_ms * 1000
    }
    #[unsafe(no_mangle)]
    extern "C" fn pil_metrics(_: u64, _: u64, _: u64, _: u64, _: u64) {}

    #[test]
    fn reused_frames_are_borrowed_and_advance_on_the_source_clock() {
        let data = vec![42; 2 * FRAME_BYTES];
        let mut camera = Replay::new(Clip {
            pixels: &data,
            indices: &[0, 1, 0],
        });
        camera
            .set_frame_selection(FrameSelection::LatestReady)
            .unwrap();
        camera.start(FORMAT).unwrap();
        let (capture, pixels) = camera.poll_frame_ref(1000).unwrap().unwrap();
        assert_eq!(capture.timestamp_ms, 1000);
        assert_eq!(pixels.as_ptr(), data.as_ptr());
        assert_eq!(camera.next_poll_at_ms(), Some(1059));
        assert!(camera.poll_frame_ref(1058).unwrap().is_none());
        let (capture, pixels) = camera.poll_frame_ref(1240).unwrap().unwrap();
        assert_eq!(capture.timestamp_ms, 1235);
        assert_eq!(pixels.as_ptr(), data[FRAME_BYTES..].as_ptr());
        assert_eq!(camera.superseded_frames(), Some(3));
        assert_eq!(camera.poll_frame_ref(1239), Err(DeviceError::InvalidData));
        camera.stop().unwrap();
        assert!(camera.source_frame().is_none());
        camera.start(FORMAT).unwrap();
        assert_eq!(
            camera.poll_frame_ref(2000).unwrap().unwrap().0.timestamp_ms,
            2000
        );
        assert_eq!(camera.superseded_frames(), Some(0));
    }
}
