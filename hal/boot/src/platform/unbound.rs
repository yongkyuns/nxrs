use crate::{Control, DeviceError, ResetCause, State};

/// Read the hardware reset cause; returns `Unsupported` when unbound.
pub fn reset_cause() -> Result<ResetCause, DeviceError> {
    Err(DeviceError::Unsupported)
}

/// Acquire bootloader control; returns `Unsupported` when unbound.
pub fn open() -> Result<impl Control, DeviceError> {
    struct Unavailable;
    impl Control for Unavailable {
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
    Err::<Unavailable, _>(DeviceError::Unsupported)
}
