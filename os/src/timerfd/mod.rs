//! Timer descriptor behavior shared by Linux and NuttX.
use std::{
    fs::File,
    io::{self, Read},
};

pub(crate) struct Timer(pub(crate) File);

impl Timer {
    pub(crate) fn wait(&mut self) -> io::Result<()> {
        // NuttX writes a native integer directly into the supplied buffer.
        #[repr(align(8))]
        struct Counter([u8; 8]);
        let mut count = Counter([0; 8]);
        let size = loop {
            match self.0.read(&mut count.0) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => break result?,
            }
        };
        // NuttX also defines a 32-bit counter on targets without int64.
        if !matches!(size, 4 | 8) || count.0.iter().all(|byte| *byte == 0) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(())
    }
}
