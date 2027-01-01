//! Private console acquisition and native termios/poll translation.
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::fd::AsRawFd,
    time::{Duration, Instant},
};

#[allow(unsafe_code)]
mod ffi;

/// Acquire the configured commissioning console for exclusive byte-stream access.
/// An active owner reports `WouldBlock`. Failed mode setup or restoration
/// quarantines the console and future acquisitions report `Other`.
pub fn open() -> io::Result<Console> {
    Console::open()
}

/// Own the configured console in raw binary mode with a finite I/O timeout.
///
/// Run as the foreground console command, with other console writers disabled.
/// Each nonempty `read` or `write` waits against `timeout` for progress, subject
/// to native timer granularity and scheduling. A caller must also bound its
/// complete frame/session. No worker or queue is created.
/// Dropping the handle restores the original line discipline before releasing
/// the lease. The profile must enable a console transmit ring and enough receive
/// buffering for the largest peer burst.
pub fn open_binary(timeout: Duration) -> io::Result<impl Read + Write> {
    if timeout.is_zero() || timeout > Duration::from_millis(i32::MAX as u64) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let console = Console::open()?;
    ffi::nonblocking(console.owner.resource.file.as_raw_fd())?;
    Ok(BinaryConsole { console, timeout })
}

/// Open a separate, nonblocking writer to the configured console device.
///
/// The NuttX console record ring admits each scalar write as a unit. Profiles
/// using this writer size the ring for their largest record and line ending.
/// A configured endpoint without that contract is `InvalidInput`, not the
/// unbound provider's `Unsupported` result.
pub fn try_output() -> io::Result<impl Write> {
    if env!("CONSOLE_DEVICE") != "/dev/console" {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // A duplicated descriptor shares file status flags with the shell.
    let file = OpenOptions::new()
        .write(true)
        .open(env!("CONSOLE_DEVICE"))?;
    ffi::nonblocking(file.as_raw_fd())?;
    Ok(file)
}

use crate::ownership::{Lease, Owner, Restore};
static TAKEN: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
struct Mode {
    file: File,
    saved: [u32; 6],
}
impl Restore for Mode {
    fn restore(&mut self) -> io::Result<()> {
        ffi::mode(self.file.as_raw_fd(), &mut self.saved, false)
    }
}
/// An owned NuttX console endpoint. The caller owns its byte-stream I/O.
pub struct Console {
    owner: Owner<'static, Mode>,
}
impl Console {
    fn open() -> io::Result<Self> {
        let mut lease = Lease::acquire(&TAKEN)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(env!("CONSOLE_DEVICE"))?;
        let mut mode = Mode {
            file,
            saved: [0; 6],
        };
        lease.mark_uncertain();
        ffi::mode(mode.file.as_raw_fd(), &mut mode.saved, true)?;
        lease.restored();
        Ok(Self {
            owner: Owner::new(mode, lease),
        })
    }
}
impl Read for Console {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        if !ffi::ready(self.owner.resource.file.as_raw_fd())? {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.owner.resource.file.read(bytes)
    }
}
impl Write for Console {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.owner.resource.file.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.owner.resource.file.flush()
    }
}

struct BinaryConsole {
    console: Console,
    timeout: Duration,
}

impl BinaryConsole {
    fn wait(&self, writing: bool, deadline: Instant) -> io::Result<()> {
        loop {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return Err(io::ErrorKind::TimedOut.into());
            };
            // Round up to the native millisecond wait; the next check retains
            // the original deadline across interrupted or empty poll results.
            let milliseconds = remaining
                .as_millis()
                .saturating_add(1)
                .min(i32::MAX as u128);
            if ffi::wait(
                self.console.owner.resource.file.as_raw_fd(),
                writing,
                milliseconds as i32,
            )? {
                return Ok(());
            }
        }
    }
}

impl Read for BinaryConsole {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let deadline = Instant::now() + self.timeout;
        self.wait(false, deadline)?;
        // The foreground session is the only reader. Do not spin if readiness
        // races with an unexpected consumer or the driver makes no progress.
        self.console.owner.resource.file.read(bytes)
    }
}

impl Write for BinaryConsole {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let deadline = Instant::now() + self.timeout;
        self.wait(true, deadline)?;
        // The console ring admits scalar writes atomically. POLLOUT means
        // some space, not necessarily room for this whole frame. Bound the
        // write to the available space to avoid spinning on a partial ring.
        let room = ffi::write_room(self.console.owner.resource.file.as_raw_fd())?;
        if room == 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let count = bytes.len().min(room);
        self.console.owner.resource.file.write(&bytes[..count])
    }

    fn flush(&mut self) -> io::Result<()> {
        // Like File::flush, this acknowledges writes admitted by the native
        // driver; it does not wait for the USB host to consume them.
        self.console.owner.resource.file.flush()
    }
}
