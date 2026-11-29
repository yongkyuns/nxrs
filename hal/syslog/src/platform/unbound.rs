use std::io::{self, Read};

#[derive(Clone, Copy, Debug)]
pub struct Sink(());

impl Sink {
    pub fn write(&self, _: &[u8]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[derive(Debug)]
pub struct Reader(());

impl Read for Reader {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

pub fn sink() -> io::Result<Sink> {
    Err(io::ErrorKind::Unsupported.into())
}

pub fn open() -> io::Result<Reader> {
    Err(io::ErrorKind::Unsupported.into())
}
