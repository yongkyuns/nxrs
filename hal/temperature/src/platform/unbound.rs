use crate::{Device, DeviceError, Progress, Retirement, Sealed, Session};

struct Unavailable;
impl Sealed for Unavailable {}
impl Device for Unavailable {
    fn open(&'static self) -> Result<impl Session + Send + 'static, DeviceError> {
        Err::<Unavailable, _>(DeviceError::Unsupported)
    }
}
impl Session for Unavailable {
    fn sample(&mut self) -> Result<Progress, DeviceError> {
        Err(DeviceError::Unsupported)
    }
    fn close(&mut self) -> Result<Retirement, DeviceError> {
        Ok(Retirement::Closed)
    }
}

/// Catalogue construction for the unbound temperature provider.
pub mod construction {
    /// Default named temperature device accessors.
    pub mod devices {
        /// Return the canonical unavailable temperature sensor instance.
        pub fn primary_temperature() -> &'static impl crate::Device {
            &super::super::Unavailable
        }
    }
}
