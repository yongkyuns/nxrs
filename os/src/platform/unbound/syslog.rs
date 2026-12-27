use std::io::{self, Read};

pub fn write(_: crate::syslog::Priority, _: &[u8]) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[derive(Debug)]
pub struct Reader(());

impl Read for Reader {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

pub fn prepare() -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

pub fn open() -> io::Result<Reader> {
    Err(io::ErrorKind::Unsupported.into())
}
