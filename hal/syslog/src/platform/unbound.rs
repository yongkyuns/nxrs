use std::io::{self, Read};

/// Write diagnostic bytes at the requested priority; returns `Unsupported` when unbound.
pub fn write(_: crate::Priority, _: &[u8]) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Placeholder reader for an unavailable system log.
#[derive(Debug)]
pub struct Reader(());

impl Read for Reader {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Prepare system log access; returns `Unsupported` when unbound.
pub fn prepare() -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Acquire the system log reader; returns `Unsupported` when unbound.
pub fn open() -> io::Result<Reader> {
    Err(io::ErrorKind::Unsupported.into())
}
