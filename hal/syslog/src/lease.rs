use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
};

static READER_TAKEN: AtomicBool = AtomicBool::new(false);

#[derive(Debug)]
pub(crate) struct Lease;

impl Lease {
    pub(crate) fn acquire() -> io::Result<Self> {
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
