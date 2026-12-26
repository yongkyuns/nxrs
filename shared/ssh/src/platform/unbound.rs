use std::io;

pub struct Session;

pub fn start() -> io::Result<Option<Session>> {
    Ok(None)
}

impl Session {
    pub fn wait_ready(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::NotConnected.into())
    }

    pub fn is_retired(&self) -> bool {
        true
    }

    pub fn request_stop(&mut self) {}

    pub fn stop(&mut self) -> io::Result<()> {
        Ok(())
    }
}
