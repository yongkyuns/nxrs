//! Native board-owned I2C master used for kernel device registration.
use super::{Error, bus::transfer, ffi};
use embedded_hal::i2c::{ErrorType, I2c, Operation};
use std::{ffi::c_void, ptr::NonNull};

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
