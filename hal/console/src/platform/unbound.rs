use std::io::{self, Read, Write};
use std::time::Duration;
struct Unavailable;
impl Read for Unavailable {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
impl Write for Unavailable {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn flush(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
/// Open the configured commissioning byte stream; returns `Unsupported` when unbound.
pub fn open() -> io::Result<impl Read + Write> {
    Err::<Unavailable, _>(io::ErrorKind::Unsupported.into())
}

/// A binary console requires an explicitly bound native console provider.
pub fn open_binary(_: Duration) -> io::Result<impl Read + Write> {
    Err::<Unavailable, _>(io::ErrorKind::Unsupported.into())
}

/// Try to acquire the configured diagnostic output; returns `Unsupported` when unbound.
pub fn try_output() -> io::Result<impl Write> {
    Err::<Unavailable, _>(io::ErrorKind::Unsupported.into())
}
