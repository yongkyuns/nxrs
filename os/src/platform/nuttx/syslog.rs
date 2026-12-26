//! One native RAMLOG channel, with a separately owned nonblocking reader.
use std::{
    fs::File,
    io::{self, Read},
    sync::atomic::{AtomicBool, Ordering},
};

fn device_path() -> io::Result<&'static str> {
    if cfg!(os_ramlog) {
        if let Some(path) = option_env!("NXRS_SYSLOG_DEVICE") {
            return Ok(path);
        }
    }
    Err(io::Error::from_raw_os_error(libc::EINVAL))
}

/// Stateless access to the admitted native diagnostic channel.
#[derive(Clone, Copy, Debug)]
pub struct Sink(());

impl Sink {
    /// Publish at most `MAX_WRITE_LEN` bytes in one native call.
    ///
    /// Success means the channel accepted the bytes. RAMLOG can overwrite
    /// unread history and does not report that loss. This never retries a
    /// partial or failed write and is not a panic or ISR API.
    #[allow(unsafe_code)]
    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() > crate::syslog::MAX_WRITE_LEN {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        #[cfg(os_ramlog)]
        {
            // SAFETY: the native channel is admitted before constructing Sink;
            // this synchronous call borrows one live, bounded byte span.
            let written = unsafe { libc::syslog_write(bytes.as_ptr().cast(), bytes.len()) };
            if written < 0 {
                let errno = written
                    .checked_neg()
                    .and_then(|value| i32::try_from(value).ok())
                    .unwrap_or(libc::EIO);
                return Err(io::Error::from_raw_os_error(errno));
            }
            if written as usize != bytes.len() {
                return Err(io::ErrorKind::WriteZero.into());
            }
            Ok(())
        }
        #[cfg(not(os_ramlog))]
        Err(io::Error::from_raw_os_error(libc::EINVAL))
    }
}

/// Admit the native channel and initialize its first-use storage during setup.
///
/// The short startup line is intentional: zero-length syslog writes do not
/// enter RAMLOG, whose first real write may clear the entire native buffer.
pub fn sink() -> io::Result<Sink> {
    device_path()?;
    let sink = Sink(());
    sink.write(b"syslog: RAM log online\n")?;
    Ok(sink)
}

static READER_TAKEN: AtomicBool = AtomicBool::new(false);

#[derive(Debug)]
struct Lease;

impl Lease {
    fn acquire() -> io::Result<Self> {
        READER_TAKEN
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| io::Error::from(io::ErrorKind::AlreadyExists))?;
        Ok(Self)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        READER_TAKEN.store(false, Ordering::Release);
    }
}

/// The sole reader acquired through this HAL, with an independent native cursor.
///
/// Opening allocates native descriptor/reader state. Retain this reader across
/// connection replacement; close it only when its execution owner has stopped.
#[derive(Debug)]
pub struct Reader {
    // Fields drop in declaration order: close the native reader before making
    // the HAL lease available to another owner.
    file: File,
    _lease: Lease,
}

/// Open the configured native RAMLOG device during owner setup.
pub fn open() -> io::Result<Reader> {
    let path = device_path()?;
    let lease = Lease::acquire()?;
    let file = File::open(path)?;
    Ok(Reader {
        file,
        _lease: lease,
    })
}

impl Read for Reader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let len = bytes.len().min(crate::syslog::MAX_READ_LEN);
        match self.file.read(&mut bytes[..len]) {
            Ok(0) => Err(io::ErrorKind::WouldBlock.into()),
            result => result,
        }
    }
}
