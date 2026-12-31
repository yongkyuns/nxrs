use std::io;

pub(crate) struct Timer;

pub(crate) fn start(_: i32) -> io::Result<Timer> {
    Err(io::ErrorKind::Unsupported.into())
}

impl Timer {
    pub(crate) fn wait(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}
