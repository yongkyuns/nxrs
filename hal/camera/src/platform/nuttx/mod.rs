//! NuttX's standard capture queue. Driver buffers never borrow app memory.
#![allow(unsafe_code)]

use crate::{Camera, Capture, DeviceError, Format, FrameSelection, JpegQuality, PixelFormat};
use std::alloc::{Layout, alloc_zeroed, dealloc};
use std::fs::{File, OpenOptions};
use std::os::fd::{AsRawFd, IntoRawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

// The single native sensor adapter publishes its configured startup requirement
// before the camera endpoint begins capture. Native sensors that do not supply
// a timing contract leave it at zero.
static SENSOR_STARTUP_MIN_FPS: AtomicU32 = AtomicU32::new(0);

const STARTUP_RETRIES: u8 = 2;
const STOP_TIMEOUT: Duration = Duration::from_millis(250);
const STOP_RETRY: Duration = Duration::from_millis(1);

struct StartupCadence {
    minimum_fps: u32,
    first: Option<(u32, u64)>,
}

impl StartupCadence {
    fn observe(&mut self, sequence: u32, timestamp_ms: u64) -> Option<bool> {
        let (first_sequence, first_ms) = *self.first.get_or_insert((sequence, timestamp_ms));
        let intervals = sequence.wrapping_sub(first_sequence);
        if intervals < 3 {
            return None;
        }
        let elapsed = timestamp_ms.saturating_sub(first_ms);
        Some(
            intervals <= 32
                && elapsed != 0
                && elapsed.saturating_mul(u64::from(self.minimum_fps))
                    <= u64::from(intervals) * 1000,
        )
    }
}

mod ffi;
use self::ffi::{
    camera_buffers, camera_dequeue, camera_dma_alloc_internal, camera_dma_free_internal,
    camera_format, camera_open_flags, camera_quality, camera_queue, camera_stream,
    camera_wait_ready, rc_nx_close,
};
#[cfg(feature = "vector-jpeg")]
pub(crate) use ffi::vector::VectorOperations as JpegOperations;
#[cfg(all(feature = "software-jpeg", not(feature = "vector-jpeg")))]
pub(crate) use jpeg_encoder::DefaultOperations as JpegOperations;

#[cfg(not(test))]
const DMA_INTERNAL: bool = match env!("CAMERA_DMA_MEMORY").as_bytes() {
    b"internal" => true,
    b"user" => false,
    _ => panic!("invalid camera DMA memory setting"),
};
#[cfg(not(test))]
const BUFFER_COUNT: usize = match env!("CAMERA_DMA_BUFFER_COUNT").as_bytes() {
    b"1" => 1,
    b"2" => 2,
    b"3" => 3,
    _ => panic!("invalid camera DMA buffer count"),
};
#[cfg(test)]
const DMA_INTERNAL: bool = false;
#[cfg(test)]
const BUFFER_COUNT: usize = 2;

#[cfg(not(test))]
const DEVICE_PATH: &str = env!("CAMERA_DEVICE");
// Host tests exercise the production ownership code without camera hardware.
#[cfg(test)]
const DEVICE_PATH: &str = "/dev/null";

fn status(code: i32) -> Result<(), DeviceError> {
    match code {
        0 => Ok(()),
        -1 => Err(DeviceError::Unsupported),
        -2 => Err(DeviceError::Busy),
        -3 => Err(DeviceError::Timeout),
        -4 => Err(DeviceError::Full),
        -5 => Err(DeviceError::InvalidData),
        _ => Err(DeviceError::Io),
    }
}

// Convert big-endian RGB565 during the copy, avoiding a second PSRAM pass.
fn copy_rgb565_le(source: &[u8], destination: &mut [u8]) {
    // SAFETY: u32 admits every bit pattern. The slices are disjoint, and the
    // returned word views cover only aligned, complete words in each slice.
    let (source_prefix, source_words, source_tail) = unsafe { source.align_to::<u32>() };
    let (destination_prefix, destination_words, destination_tail) =
        unsafe { destination.align_to_mut::<u32>() };
    if source_prefix.is_empty() && destination_prefix.is_empty() {
        for (input, output) in source_words.iter().zip(destination_words) {
            *output = ((*input & 0x00ff_00ff) << 8) | ((*input & 0xff00_ff00) >> 8);
        }
        if source_tail.len() == 2 {
            destination_tail.copy_from_slice(&[source_tail[1], source_tail[0]]);
        }
    } else {
        for (input, output) in source
            .as_chunks::<2>()
            .0
            .iter()
            .zip(destination.as_chunks_mut::<2>().0)
        {
            *output = [input[1], input[0]];
        }
    }
}

struct Buffer {
    pointer: NonNull<u8>,
    layout: Layout,
}

impl Buffer {
    fn new(bytes: usize) -> Result<Self, DeviceError> {
        let layout = Layout::from_size_align(bytes, 64).map_err(|_| DeviceError::Full)?;
        // SAFETY: nonzero checked frame size, matching layout retained for Drop.
        let pointer = NonNull::new(unsafe {
            if DMA_INTERNAL {
                camera_dma_alloc_internal(bytes)
            } else {
                alloc_zeroed(layout)
            }
        })
        .ok_or(DeviceError::Full)?;
        Ok(Self { pointer, layout })
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: only released after capture is quiescent; exact allocation layout.
        unsafe {
            if DMA_INTERNAL {
                camera_dma_free_internal(self.pointer.as_ptr());
            } else {
                dealloc(self.pointer.as_ptr(), self.layout);
            }
        };
    }
}

pub(super) struct LiveCamera {
    file: Option<File>,
    buffers: [Option<Buffer>; BUFFER_COUNT],
    format: Option<Format>,
    // Explicit request survives stop; None leaves the driver's default alone.
    jpeg_quality: Option<JpegQuality>,
    swap: bool,
    queued: [bool; BUFFER_COUNT],
    ready: Option<ReadyFrame>,
    held: Option<(ReadyFrame, Capture)>,
    stream_may_run: bool,
    next_poll_ms: Option<u64>,
    close_error: Option<DeviceError>,
    last_poll_ms: Option<u64>,
    fault: Option<DeviceError>,
    discarded_frames: u64,
    superseded_frames: u64,
    selection: FrameSelection,
    last_capture_ms: u64,
    next_native_sequence: u32,
}

#[derive(Clone, Copy)]
struct ReadyFrame {
    index: usize,
    bytes: usize,
    timestamp_ms: u64,
    native_timestamp_ms: u64,
    sequence: u32,
}

impl LiveCamera {
    pub fn acquire() -> Result<Self, DeviceError> {
        crate::ownership::acquire()?;
        Ok(Self {
            file: None,
            buffers: [const { None }; BUFFER_COUNT],
            format: None,
            jpeg_quality: None,
            swap: false,
            queued: [false; BUFFER_COUNT],
            ready: None,
            held: None,
            stream_may_run: false,
            next_poll_ms: None,
            close_error: None,
            last_poll_ms: None,
            fault: None,
            discarded_frames: 0,
            superseded_frames: 0,
            selection: FrameSelection::Ordered,
            last_capture_ms: 0,
            next_native_sequence: 0,
        })
    }

    fn uses_ring(&self) -> bool {
        // A borrowed image, an active DMA buffer, and a completed image
        // must be able to coexist. Smaller queues retain FIFO semantics.
        BUFFER_COUNT >= 3 && self.selection == FrameSelection::LatestReady
    }

    fn configure(&mut self, requested: Format) -> Result<(), DeviceError> {
        let pixels = match requested.pixels {
            PixelFormat::Rgb565 => 1,
            PixelFormat::Jpeg => 2,
            PixelFormat::Yuyv => 4,
            PixelFormat::Gray8 => return Err(DeviceError::Unsupported),
        };
        if requested.width == 0
            || requested.height == 0
            || (requested.pixels == PixelFormat::Yuyv && !requested.width.is_multiple_of(2))
        {
            return Err(DeviceError::InvalidData);
        }
        // V4L2's NuttX capture upper half requires this maximum extent for JPEG too.
        let capacity = usize::from(requested.width)
            .checked_mul(usize::from(requested.height))
            .and_then(|value| value.checked_mul(2))
            .ok_or(DeviceError::Full)?;
        // SAFETY: obtains a target-defined open flag, no retained pointers.
        let flags = unsafe { camera_open_flags() };
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(flags)
            .open(DEVICE_PATH)
            .map_err(|_| DeviceError::Io)?;
        self.file = Some(file);
        let fd = self.file.as_ref().unwrap().as_raw_fd();
        let (mut width, mut height, mut actual) = (0, 0, 0);
        // SAFETY: scalar outputs live through the synchronous target-header shim.
        let mut code = unsafe {
            camera_format(
                fd,
                requested.width,
                requested.height,
                pixels,
                &mut width,
                &mut height,
                &mut actual,
            )
        };
        if code == -5 && pixels == 1 {
            // Normalize a sensor's big-endian RGB565 in this provider, not the app.
            code = unsafe {
                camera_format(
                    fd,
                    requested.width,
                    requested.height,
                    3,
                    &mut width,
                    &mut height,
                    &mut actual,
                )
            };
        }
        if code == -5 {
            return Err(DeviceError::Unsupported);
        }
        status(code)?;
        if width != u32::from(requested.width)
            || height != u32::from(requested.height)
            || (actual != pixels && !(pixels == 1 && actual == 3))
        {
            return Err(DeviceError::Unsupported);
        }
        self.swap = actual == 3;
        if let Some(quality) = self.jpeg_quality {
            // SAFETY: synchronous scalar control; the shim uses target V4L2 headers.
            status(unsafe { camera_quality(fd, quality.get()) })?;
        }
        for buffer in self.buffers.iter_mut() {
            *buffer = Some(Buffer::new(capacity)?);
        }
        // SAFETY: owned descriptor and retained FIFO allocations with stable addresses.
        status(unsafe { camera_buffers(fd, BUFFER_COUNT as u32, u8::from(self.uses_ring())) })?;
        for index in 0..BUFFER_COUNT {
            self.queue_buffer(index)?;
        }
        self.stream_may_run = true;
        status(unsafe { camera_stream(fd, 1) })?;
        self.format = Some(requested);
        self.discarded_frames = 0;
        self.superseded_frames = 0;
        self.last_capture_ms = 0;
        self.next_native_sequence = 0;
        self.next_poll_ms = Some(0); // An active polling provider needs an initial poll.
        Ok(())
    }

    fn queue_buffer(&mut self, index: usize) -> Result<(), DeviceError> {
        let fd = self.file.as_ref().ok_or(DeviceError::Io)?.as_raw_fd();
        let buffer = self
            .buffers
            .get(index)
            .and_then(Option::as_ref)
            .ok_or(DeviceError::Io)?;
        // SAFETY: allocation is retained until stream-off; no Rust slice aliases DMA.
        status(unsafe {
            camera_queue(
                fd,
                index as u32,
                buffer.pointer.as_ptr(),
                buffer.layout.size(),
            )
        })?;
        self.queued[index] = true;
        Ok(())
    }
    fn recycle(&mut self, index: usize) -> Result<(), DeviceError> {
        if let Err(error) = self.queue_buffer(index) {
            self.fault = Some(error);
            self.next_poll_ms = None;
            return Err(error);
        }
        Ok(())
    }

    fn dequeue_ready(&mut self, now_ms: u64) -> Result<Option<ReadyFrame>, DeviceError> {
        let format = self.format.ok_or(DeviceError::Io)?;
        if let Some(error) = self.fault {
            return Err(error);
        }
        if self.last_poll_ms.is_some_and(|previous| now_ms < previous) {
            return Err(DeviceError::InvalidData);
        }
        self.last_poll_ms = Some(now_ms);
        if let Some((held, _)) = self.held.take() {
            self.recycle(held.index)?;
        }
        let fd = self.file.as_ref().ok_or(DeviceError::Io)?.as_raw_fd();
        // Retain a frame across caller capacity retries. On a new poll,
        // inspect at most the configured FIFO depth, even if DMA refills
        // a recycled buffer while this call is running.
        let limit = match (self.ready, self.selection) {
            (Some(_), _) => 0,
            (None, FrameSelection::Ordered) => 1,
            (None, FrameSelection::LatestReady) => BUFFER_COUNT,
        };
        for _ in 0..limit {
            let (mut index, mut address, mut capacity, mut bytes, mut flags) = (0, 0, 0, 0, 0);
            let mut age_ms = 0;
            let mut native_timestamp_ms = u64::MAX;
            let mut sequence = 0;
            // SAFETY: fixed-width outputs; O_NONBLOCK prevents waiting for a frame.
            let code = unsafe {
                camera_dequeue(
                    fd,
                    &mut index,
                    &mut address,
                    &mut capacity,
                    &mut bytes,
                    &mut flags,
                    &mut age_ms,
                    &mut native_timestamp_ms,
                    &mut sequence,
                )
            };
            if code == 1 {
                break;
            }
            if let Err(error) = status(code) {
                self.fault = Some(error);
                self.next_poll_ms = None;
                return Err(error);
            }
            let index = index as usize;
            let Some(queued) = self.queued.get_mut(index) else {
                self.fault = Some(DeviceError::InvalidData);
                self.next_poll_ms = None;
                return Err(DeviceError::InvalidData);
            };
            if !*queued {
                self.fault = Some(DeviceError::InvalidData);
                self.next_poll_ms = None;
                return Err(DeviceError::InvalidData);
            }
            *queued = false;
            let buffer = self.buffers[index].as_ref().ok_or(DeviceError::Io)?;
            if flags > 1
                || address != buffer.pointer.as_ptr() as usize
                || capacity as usize != buffer.layout.size()
                || bytes as usize > buffer.layout.size()
            {
                self.fault = Some(DeviceError::InvalidData);
                self.next_poll_ms = None;
                return Err(DeviceError::InvalidData);
            }
            if self.uses_ring() {
                // The native queue can overwrite completed images while
                // the consumer is busy. Sequence gaps account for them.
                let missed = sequence.wrapping_sub(self.next_native_sequence);
                self.next_native_sequence = sequence.wrapping_add(1);
                self.superseded_frames = self.superseded_frames.saturating_add(u64::from(missed));
            }
            if flags == 1 {
                // V4L2_BUF_FLAG_ERROR is a recoverable frame error. The C
                // bridge normalizes that flag; ownership checks above still
                // apply. Never copy or publish its possibly corrupt payload.
                self.discarded_frames = self.discarded_frames.saturating_add(1);
                self.recycle(index)?;
                continue;
            }
            if !format.accepts_len(bytes as usize) {
                self.fault = Some(DeviceError::InvalidData);
                self.next_poll_ms = None;
                return Err(DeviceError::InvalidData);
            }
            // Map the native monotonic age into the caller clock. Clamp
            // small scheduling/rounding differences to preserve order.
            let timestamp_ms = now_ms.saturating_sub(age_ms).max(self.last_capture_ms);
            if let Some(previous) = self.ready.replace(ReadyFrame {
                index,
                bytes: bytes as usize,
                timestamp_ms,
                native_timestamp_ms,
                sequence,
            }) {
                self.recycle(previous.index)?;
                self.superseded_frames = self.superseded_frames.saturating_add(1);
            }
        }
        if self.ready.is_none() {
            self.next_poll_ms = Some(now_ms.saturating_add(5));
        }
        Ok(self.ready)
    }

    fn qualify_startup(&mut self, minimum_fps: u32) -> Result<bool, DeviceError> {
        let start = Instant::now();
        let deadline = Duration::from_secs(2);
        let mut cadence = StartupCadence {
            minimum_fps,
            first: None,
        };
        loop {
            let remaining = deadline.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return Ok(false);
            }
            let fd = self.file.as_ref().ok_or(DeviceError::Io)?.as_raw_fd();
            // Poll waits for native capture readiness; startup has a fixed deadline.
            let result = unsafe { camera_wait_ready(fd, remaining.as_millis().max(1) as i32) };
            if result == 1 {
                continue;
            }
            if result == -3 {
                return Ok(false);
            }
            status(result)?;
            let Some(frame) = self.dequeue_ready(start.elapsed().as_millis() as u64)? else {
                continue;
            };
            self.ready = None;
            self.recycle(frame.index)?;
            if frame.native_timestamp_ms == u64::MAX {
                return Err(DeviceError::InvalidData);
            }
            if let Some(qualified) = cadence.observe(frame.sequence, frame.native_timestamp_ms) {
                // Qualification uses its own clock origin. Normal delivery
                // starts with the caller's independent monotonic time domain.
                self.last_poll_ms = None;
                self.next_poll_ms = Some(0);
                self.discarded_frames = 0;
                self.superseded_frames = 0;
                return Ok(qualified);
            }
        }
    }
}

impl Camera for LiveCamera {
    fn set_frame_selection(&mut self, selection: FrameSelection) -> Result<(), DeviceError> {
        if self.file.is_some() || self.stream_may_run {
            return Err(DeviceError::Busy);
        }
        self.selection = selection;
        Ok(())
    }

    fn superseded_frames(&self) -> Option<u64> {
        Some(self.superseded_frames)
    }

    fn set_jpeg_quality(&mut self, quality: JpegQuality) -> Result<(), DeviceError> {
        if let Some(error) = self.close_error {
            return Err(error);
        }
        if self.file.is_some() || self.stream_may_run {
            return Err(DeviceError::Busy);
        }
        self.jpeg_quality = Some(quality);
        Ok(())
    }

    fn start(&mut self, requested: Format) -> Result<Format, DeviceError> {
        if self.file.is_some() {
            return Err(DeviceError::Busy);
        }
        if let Some(error) = self.close_error {
            return Err(error);
        }
        for _ in 0..=STARTUP_RETRIES {
            if let Err(error) = self.configure(requested) {
                self.stop()?;
                return Err(error);
            }
            let minimum_fps = SENSOR_STARTUP_MIN_FPS.load(Ordering::Acquire);
            if minimum_fps == 0 {
                return Ok(requested);
            }
            match self.qualify_startup(minimum_fps) {
                Ok(true) => return Ok(requested),
                Ok(false) => self.stop()?,
                Err(error) => {
                    self.stop()?;
                    return Err(error);
                }
            }
        }
        Err(DeviceError::Timeout)
    }

    fn poll_frame(
        &mut self,
        now_ms: u64,
        destination: &mut [u8],
    ) -> Result<Option<Capture>, DeviceError> {
        let Some(ready) = self.dequeue_ready(now_ms)? else {
            return Ok(None);
        };
        let format = self.format.ok_or(DeviceError::Io)?;
        if destination.len() < ready.bytes {
            return Err(DeviceError::Full);
        }
        let buffer = self.buffers[ready.index].as_ref().ok_or(DeviceError::Io)?;
        // SAFETY: successful dequeue ended this buffer's DMA ownership. Requeue only
        // after the copy so the driver cannot overwrite bytes while Rust reads them.
        // The caller's destination is disjoint from the provider-owned DMA allocation.
        if self.swap {
            // SAFETY: the dequeued allocation owns at least `ready.bytes`.
            let source =
                unsafe { core::slice::from_raw_parts(buffer.pointer.as_ptr(), ready.bytes) };
            copy_rgb565_le(source, &mut destination[..ready.bytes]);
        } else {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    buffer.pointer.as_ptr(),
                    destination.as_mut_ptr(),
                    ready.bytes,
                )
            };
        }
        self.ready = None;
        self.recycle(ready.index)?;
        self.next_poll_ms = Some(now_ms);
        self.last_capture_ms = ready.timestamp_ms;
        Ok(Some(Capture {
            format,
            len: ready.bytes,
            timestamp_ms: ready.timestamp_ms,
        }))
    }

    fn poll_frame_ref(&mut self, now_ms: u64) -> Result<Option<(Capture, &[u8])>, DeviceError> {
        let Some(ready) = self.dequeue_ready(now_ms)? else {
            return Ok(None);
        };
        let format = self.format.ok_or(DeviceError::Io)?;
        if self.swap {
            let buffer = self.buffers[ready.index].as_mut().ok_or(DeviceError::Io)?;
            // SAFETY: dequeue transferred exclusive ownership from DMA.
            let bytes =
                unsafe { core::slice::from_raw_parts_mut(buffer.pointer.as_ptr(), ready.bytes) };
            for pixel in bytes.as_chunks_mut::<2>().0 {
                pixel.swap(0, 1);
            }
        }
        self.ready = None;
        self.last_capture_ms = ready.timestamp_ms;
        self.held = Some((
            ready,
            Capture {
                format,
                len: ready.bytes,
                timestamp_ms: ready.timestamp_ms,
            },
        ));
        self.next_poll_ms = Some(now_ms);
        Ok(self.source_frame())
    }

    fn source_frame(&self) -> Option<(Capture, &[u8])> {
        let (held, capture) = self.held?;
        let buffer = self.buffers[held.index].as_ref()?;
        // SAFETY: the held buffer is dequeued and remains out of the
        // native FIFO until the next mutable poll, or quiescent stop.
        let bytes = unsafe { core::slice::from_raw_parts(buffer.pointer.as_ptr(), held.bytes) };
        Some((capture, bytes))
    }

    fn next_poll_at_ms(&self) -> Option<u64> {
        self.next_poll_ms
    }

    fn discarded_frames(&self) -> Option<u64> {
        Some(self.discarded_frames)
    }

    fn stop(&mut self) -> Result<(), DeviceError> {
        if let Some(error) = self.close_error {
            return Err(error);
        }
        if let Some(file) = &self.file {
            if self.stream_may_run {
                // DMA abort or waiter retirement may temporarily refuse STREAMOFF.
                // Retain the descriptor and allocations and close frame admission
                // until native stop acknowledges that all owners have retired.
                self.ready = None;
                self.held = None;
                self.next_poll_ms = None;
                let until = Instant::now() + STOP_TIMEOUT;
                let result = loop {
                    let result = status(unsafe { camera_stream(file.as_raw_fd(), 0) });
                    if result != Err(DeviceError::Busy) {
                        break result;
                    }
                    let remaining = until.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        break Err(DeviceError::Timeout);
                    }
                    // STREAMOFF has no retirement notification. Yield to any
                    // worker still holding native state before the next attempt.
                    std::thread::sleep(remaining.min(STOP_RETRY));
                };
                if let Err(error) = result {
                    self.fault = Some(error);
                    return Err(error);
                }
                self.stream_may_run = false;
            }
        }
        let result = if let Some(file) = self.file.take() {
            // SAFETY: consume the sole File owner; NuttX uninstalls even a failed close.
            status(unsafe { rc_nx_close(file.into_raw_fd()) })
        } else {
            Ok(())
        };
        self.buffers = [const { None }; BUFFER_COUNT];
        self.format = None;
        self.queued = [false; BUFFER_COUNT];
        self.ready = None;
        self.held = None;
        self.next_poll_ms = None;
        self.last_poll_ms = None;
        self.fault = None;
        self.close_error = result.err();
        result
    }
}

impl Drop for LiveCamera {
    fn drop(&mut self) {
        if self.stop().is_err() && self.stream_may_run {
            // Fail closed: never free DMA memory or admit a new owner without quiescence.
            for buffer in &mut self.buffers {
                if let Some(buffer) = buffer.take() {
                    std::mem::forget(buffer);
                }
            }
            if let Some(file) = self.file.take() {
                std::mem::forget(file);
            }
            return;
        }
        crate::ownership::release();
    }
}

pub fn open() -> Result<impl crate::Camera, crate::DeviceError> {
    let camera = LiveCamera::acquire()?;
    cfg_if::cfg_if! {
        if #[cfg(feature = "software-jpeg")] {
            Ok(crate::encode_jpeg(camera))
        } else {
            Ok(camera)
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(feature = "native-sensor")]
pub(crate) mod sensor;
