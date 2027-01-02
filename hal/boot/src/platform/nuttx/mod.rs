use crate::{DeviceError, ResetCause};

#[allow(unsafe_code)]
mod ffi;

// Direct-boot profiles provide reset diagnostics but do not link MCUboot.
cfg_if::cfg_if! {
    if #[cfg(boot_update_control)] {
        mod update;
        pub(crate) use update::{open, Controller};
    } else {
        pub(crate) use crate::unavailable::{open, Controller};
    }
}

/// Query the previous reset without opening the firmware update controller.
pub fn reset_cause() -> Result<ResetCause, DeviceError> {
    ffi::reset_cause()
}
