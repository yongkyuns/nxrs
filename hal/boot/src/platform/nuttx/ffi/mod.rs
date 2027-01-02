//! Reset diagnostics available independently of the native update SDK.
use crate::{DeviceError, ResetCause};
use core::ffi::c_int;

unsafe extern "C" {
    fn boot_reset_cause() -> c_int;
}

#[cfg(boot_update_control)]
pub(super) mod update;

pub(super) fn reset_cause() -> Result<ResetCause, DeviceError> {
    // SAFETY: the bridge queries the board synchronously and returns a scalar.
    match unsafe { boot_reset_cause() } {
        0 => Ok(ResetCause::Unknown),
        1 => Ok(ResetCause::ChipReset),
        2 => Ok(ResetCause::Brownout),
        3 => Ok(ResetCause::Software),
        4 => Ok(ResetCause::ExternalPin),
        5 => Ok(ResetCause::LowPower),
        6 => Ok(ResetCause::MainWatchdog),
        7 => Ok(ResetCause::RtcWatchdog),
        -1 => Err(DeviceError::Unsupported),
        _ => Err(DeviceError::Io),
    }
}
