use crate::{Error, Geometry, Partition};

struct Unavailable;

impl Partition for Unavailable {
    fn geometry(&self) -> Geometry {
        unreachable!()
    }

    fn read(&mut self, _: u32, _: &mut [u8]) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    fn program(&mut self, _: u32, _: &[u8]) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    fn erase(&mut self, _: u32, _: u32) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}

/// Acquire exclusive access to the configured raw NOR partition.
pub fn open() -> Result<impl Partition, Error> {
    Err::<Unavailable, _>(Error::Unsupported)
}

/// Acquire a mapped partition on an unavailable provider.
pub fn open_mapped(_: &str, _: u32) -> Result<impl Partition, Error> {
    Err::<Unavailable, _>(Error::Unsupported)
}
