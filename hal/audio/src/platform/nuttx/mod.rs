use super::events as nuttx;
use crate::ownership::Lease;
use crate::session::{InputFormat, Session, Source, DEFAULT_BUFFER_COUNT};
use crate::{
    Capture, DeviceError, Event, OrderedStream, Stream, SAMPLES_PER_BLOCK, SAMPLE_RATE_HZ,
};
use acquisition::readiness::Cancel;
use nuttx::Readiness;
use std::ffi::CString;
use std::fs::{File, OpenOptions};
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[allow(unsafe_code)]
mod ffi;

static QUEUE_NUMBER: AtomicU32 = AtomicU32::new(0);
static RETIRING: Mutex<Option<Device>> = Mutex::new(None);
const MAX_BUFFER_COUNT: usize = 3;

/// Whether this profile build supports NuttX microphone capture.
pub const AVAILABLE: bool = true;

#[cfg(not(test))]
const DEVICE_PATH: Option<&str> = option_env!("AUDIO_DEVICE");
#[cfg(test)]
const DEVICE_PATH: Option<&str> = Some("/dev/null");
#[cfg(not(test))]
const DEVICE_FORMAT: Option<&str> = option_env!("AUDIO_FORMAT");
#[cfg(test)]
const DEVICE_FORMAT: Option<&str> = Some("stereo-pcm32");
#[cfg(not(test))]
const DEVICE_SLOT: Option<&str> = option_env!("AUDIO_SLOT");
#[cfg(test)]
const DEVICE_SLOT: Option<&str> = Some("left");

struct Device {
    file: File,
    queue: Option<OwnedFd>,
    cancel: Option<Arc<File>>,
    buffers: [Option<ffi::Buffer>; MAX_BUFFER_COUNT],
    submitted: [bool; MAX_BUFFER_COUNT],
    format: InputFormat,
    reserved: bool,
    subscribed: bool,
    running: bool,
    _lease: Lease,
}

/// Acquire the selected microphone exclusively for synchronous PCM capture.
pub fn open() -> Result<impl Capture, DeviceError> {
    open_device(None)
}

/// Start latest-block microphone capture with a cancellable acquisition worker.
pub fn stream() -> Result<impl Stream, DeviceError> {
    let cancel = Cancel::new(nuttx::pipe).map_err(|_| DeviceError::Io)?;
    let reader = cancel.reader.clone();
    crate::worker::Buffered::start(cancel, crate::worker::CAPTURE_STACK_BYTES, move || {
        open_device(Some(reader))
    })
}

/// Start ordered PCM capture with a task-context, nonwaiting delivery callback.
pub fn ordered(
    sink: impl for<'a> FnMut(Event<'a>) -> messaging::DeliveryResult<Event<'a>> + Send + 'static,
) -> Result<impl OrderedStream, DeviceError> {
    let cancel = Cancel::new(nuttx::pipe).map_err(|_| DeviceError::Io)?;
    let reader = cancel.reader.clone();
    crate::worker::Ordered::start(
        cancel,
        crate::worker::CAPTURE_STACK_BYTES,
        move || open_device(Some(reader)),
        sink,
    )
}

fn open_device(cancel: Option<Arc<File>>) -> Result<Session<Device>, DeviceError> {
    let path = DEVICE_PATH.ok_or(DeviceError::Unsupported)?;
    let format =
        InputFormat::from_profile(DEVICE_FORMAT.ok_or(DeviceError::Unsupported)?, DEVICE_SLOT)?;
    open_configured(path, format, cancel)
}

fn open_configured(
    path: &str,
    format: InputFormat,
    cancel: Option<Arc<File>>,
) -> Result<Session<Device>, DeviceError> {
    // A previous Drop may have initiated stop without receiving its barrier.
    // Retry retirement before admitting a new owner for the same endpoint.
    let previous = RETIRING.lock().map_err(|_| DeviceError::Io)?.take();
    if let Some(mut previous) = previous {
        if let Err(error) = previous.retire() {
            previous.retain_for_retry();
            return Err(error);
        }
    }
    let lease = Lease::acquire()?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|_| DeviceError::Io)?;
    Session::open(Device {
        file,
        queue: None,
        cancel,
        buffers: [None, None, None],
        submitted: [false; MAX_BUFFER_COUNT],
        format,
        reserved: false,
        subscribed: false,
        running: false,
        _lease: lease,
    })
}

impl Source for Device {
    fn start(&mut self) -> Result<usize, DeviceError> {
        let fd = self.file.as_raw_fd();
        ffi::reserve(fd)?;
        self.reserved = true;
        let (channels, bits, bytes) = self.format.native();
        ffi::configure(fd, SAMPLE_RATE_HZ, channels, bits)?;
        let count = match ffi::buffer_info(fd)? {
            Some((count, size))
                if (DEFAULT_BUFFER_COUNT..=MAX_BUFFER_COUNT).contains(&count)
                    && size == u32::from(bytes) =>
            {
                count
            }
            Some(_) => return Err(DeviceError::InvalidData),
            None => DEFAULT_BUFFER_COUNT,
        };
        let number = QUEUE_NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = CString::new(format!("/nx-audio-{}-{number}", std::process::id()))
            .map_err(|_| DeviceError::InvalidData)?;
        // One dequeue per submitted buffer and room for completion and I/O error.
        let queue = ffi::queue(&name, (count + 2) as u32)?;
        let queue_fd = queue.as_raw_fd();
        self.queue = Some(queue);
        ffi::subscribe(fd, queue_fd)?;
        self.subscribed = true;
        for buffer in &mut self.buffers[..count] {
            *buffer = Some(ffi::Buffer::allocate(fd, bytes)?);
        }
        ffi::start(fd)?;
        self.running = true;
        Ok(count)
    }

    fn submit(&mut self, index: usize) -> Result<(), DeviceError> {
        if self.submitted[index] {
            return Err(DeviceError::InvalidData);
        }
        let buffer = self.buffers[index]
            .as_ref()
            .ok_or(DeviceError::InvalidData)?;
        buffer.submit(self.file.as_raw_fd())?;
        self.submitted[index] = true;
        Ok(())
    }

    fn completed(&mut self, until: Instant) -> Result<usize, DeviceError> {
        let queue = self.queue.as_ref().ok_or(DeviceError::Closed)?.as_raw_fd();
        let token = loop {
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(DeviceError::Timeout);
            }
            let milliseconds = remaining.as_millis().clamp(1, i32::MAX as u128) as i32;
            match nuttx::poll(
                queue,
                self.cancel.as_ref().map(|fd| fd.as_raw_fd()),
                milliseconds,
            ) {
                Ok(Readiness::Device) => match ffi::receive(queue) {
                    Ok(token) => break token,
                    Err(DeviceError::Busy) => continue,
                    Err(error) => return Err(error),
                },
                Ok(Readiness::Timeout) => continue,
                Ok(Readiness::Cancelled) => return Err(DeviceError::Closed),
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(DeviceError::Io),
            }
        };
        let index = self
            .buffers
            .iter()
            .position(|buffer| {
                buffer
                    .as_ref()
                    .is_some_and(|buffer| buffer.token() == token)
            })
            .ok_or(DeviceError::InvalidData)?;
        if !self.submitted[index] {
            return Err(DeviceError::InvalidData);
        }
        self.submitted[index] = false;
        Ok(index)
    }

    fn read_samples(
        &self,
        index: usize,
        samples: &mut [i16; SAMPLES_PER_BLOCK],
    ) -> Result<(), DeviceError> {
        if self.submitted[index] {
            return Err(DeviceError::InvalidData);
        }
        let buffer = self.buffers[index]
            .as_ref()
            .ok_or(DeviceError::InvalidData)?;
        self.format
            .decode(buffer.samples(self.format.native().2)?, samples)
    }

    fn retire(&mut self) -> Result<(), DeviceError> {
        let fd = self.file.as_raw_fd();
        if self.running {
            ffi::stop(fd)?;
            self.running = false;
        }
        if self.subscribed {
            ffi::unsubscribe(fd)?;
            self.subscribed = false;
        }
        for buffer in &mut self.buffers {
            if let Some(owned) = buffer.as_ref() {
                owned.free(fd)?;
                *buffer = None;
            }
        }
        if self.reserved {
            ffi::release(fd)?;
            self.reserved = false;
        }
        Ok(())
    }

    fn retain_for_retry(self) {
        let mut retiring = RETIRING.lock().unwrap_or_else(|error| error.into_inner());
        // The retained Device still holds the only admission. Either the
        // slot is empty or no further Device can have been acquired.
        assert!(retiring.is_none());
        *retiring = Some(self);
    }
}

#[cfg(all(test, not(target_os = "nuttx")))]
mod tests;
