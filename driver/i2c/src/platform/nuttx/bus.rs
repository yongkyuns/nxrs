//! Owned NuttX controller descriptor; no sensor protocol or acquisition policy.
use super::{Config, Error, ffi};
use embedded_hal::i2c::{ErrorType, I2c, Operation};
use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    os::fd::AsRawFd,
    ptr::NonNull,
};

pub struct Bus {
    file: File,
    frequency: u32,
}

impl Bus {
    pub fn open(config: Config<'_>) -> Result<Self, Error> {
        if config.frequency == 0 || config.path.is_empty() {
            return Err(Error::InvalidConfig);
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(config.path)
            .map_err(|_| Error::Io)?;
        Ok(Self {
            file,
            frequency: config.frequency,
        })
    }
}

impl ErrorType for Bus {
    type Error = Error;
}

impl I2c for Bus {
    fn transaction(
        &mut self,
        address: u8,
        operations: &mut [Operation<'_>],
    ) -> Result<(), Self::Error> {
        transfer(address, operations, |write, read| {
            ffi::transfer(self.file.as_raw_fd(), address, self.frequency, write, read)
                .map_err(|_| Error::Io)
        })
    }
}

/// A controller whose lifetime is owned by native board registration.
pub struct Controller {
    bus: NonNull<c_void>,
    frequency: u32,
}

// The native NuttX I2C controller serializes transfers. The BSP retains its
// reference until capture registration has been rolled back or retired.
#[allow(unsafe_code)]
unsafe impl Send for Controller {}

impl Controller {
    /// # Safety
    /// The BSP must hold a live native I2C master reference until this
    /// controller has been dropped. The caller owns registration/teardown.
    #[allow(unsafe_code)]
    pub unsafe fn from_raw(bus: *mut c_void, frequency: u32) -> Result<Self, Error> {
        if frequency == 0 {
            return Err(Error::InvalidConfig);
        }
        Ok(Self {
            bus: NonNull::new(bus).ok_or(Error::InvalidConfig)?,
            frequency,
        })
    }
}

impl ErrorType for Controller {
    type Error = Error;
}

impl I2c for Controller {
    fn transaction(&mut self, address: u8, operations: &mut [Operation<'_>]) -> Result<(), Error> {
        transfer(address, operations, |write, read| {
            ffi::controller_transfer(self.bus, address, self.frequency, write, read)
        })
    }
}

fn transfer(
    address: u8,
    operations: &mut [Operation<'_>],
    perform: impl FnOnce(&[u8], &mut [u8]) -> Result<(), Error>,
) -> Result<(), Error> {
    if address > 0x7f {
        return Err(Error::InvalidConfig);
    }
    let mut no_read = [];
    let (write, read): (&[u8], &mut [u8]) = match operations {
        [Operation::Write(bytes)] => (bytes, &mut no_read),
        [Operation::Read(bytes)] => (&[], bytes),
        [Operation::Write(write), Operation::Read(read)] => (write, read),
        [] => return Ok(()),
        _ => return Err(Error::Unsupported),
    };
    if write.len() > 64 || read.len() > 64 {
        return Err(Error::Unsupported);
    }
    perform(write, read)
}
