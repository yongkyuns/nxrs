use crate::{DeviceError, ResetCause};
pub(crate) use crate::unavailable::{open, Controller};

/// Read the hardware reset cause; returns `Unsupported` when unbound.
pub fn reset_cause() -> Result<ResetCause, DeviceError> {
    Err(DeviceError::Unsupported)
}
