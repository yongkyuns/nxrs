//! One native RAMLOG channel, with a separately owned nonblocking reader.
use std::{
    fs::File,
    io::{self, Read},
    sync::atomic::{AtomicBool, Ordering},
};

// Cargo supplies the device path only after checking the effective NuttX settings.
const DEVICE_PATH: &str = env!("NXRS_SYSLOG_DEVICE");

/// Submit bounded text only with the admitted RAMLOG configuration.
pub fn write(priority: crate::syslog::Priority, bytes: &[u8]) -> io::Result<()> {
    crate::unix_syslog::write(priority, bytes)
}

/// Initialize the RAM buffer during setup via a real native message.
pub fn prepare() -> io::Result<()> {
    write(crate::syslog::Priority::Info, b"syslog: RAM log online\n")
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
    let lease = Lease::acquire()?;
    let file = File::open(DEVICE_PATH)?;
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
