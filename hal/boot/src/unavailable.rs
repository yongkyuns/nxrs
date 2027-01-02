use crate::{Control, DeviceError, State};

/// Acquire bootloader control; returns `Unsupported` when unbound.
pub(crate) enum Controller {}
impl Control for Controller {
    fn stage_update(&mut self, _: &mut dyn std::io::Read, _: u32) -> Result<(), DeviceError> {
        Err(DeviceError::Unsupported)
    }
    fn state(&mut self) -> Result<State, DeviceError> {
        Err(DeviceError::Unsupported)
    }
    fn request_trial(&mut self) -> Result<(), DeviceError> {
        Err(DeviceError::Unsupported)
    }
    fn confirm(&mut self) -> Result<(), DeviceError> {
        Err(DeviceError::Unsupported)
    }
}
pub(crate) fn open() -> Result<Controller, DeviceError> {
    Err(DeviceError::Unsupported)
}
