use crate::{api::Sealed, AppliedConfig, Device, DeviceError, Event, JoinError, Session};

struct Unavailable;
impl Sealed for Unavailable {}
impl Device for Unavailable {
    fn id(&self) -> &'static str {
        "unavailable"
    }

    fn open(
        &'static self,
        _: impl FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static,
    ) -> Result<(impl Session + Send + 'static, AppliedConfig), DeviceError> {
        Err::<(Unavailable, AppliedConfig), _>(DeviceError::Unsupported)
    }
}

impl Session for Unavailable {
    fn request_stop(&mut self) -> Result<(), DeviceError> {
        Ok(())
    }
    fn is_finished(&self) -> bool {
        true
    }
    fn join(&mut self) -> Result<(), JoinError> {
        Ok(())
    }
}

/// An absent optical device cannot acquire or fabricate measurements.
pub mod construction {
    pub mod devices {
        pub fn primary_ppg() -> &'static impl crate::Device {
            &super::super::Unavailable
        }
    }
}
