use crate::{
    control::{Backend, Owner},
    DeviceError, ImageVersion, ResetCause, State,
};
use core::cell::Cell;
use core::marker::PhantomData;
use core::sync::atomic::{AtomicBool, Ordering};
#[allow(unsafe_code)]
mod ffi;

static TAKEN: AtomicBool = AtomicBool::new(false);
pub(crate) struct Provider {
    _not_sync: PhantomData<Cell<()>>,
}
impl Drop for Provider {
    fn drop(&mut self) {
        TAKEN.store(false, Ordering::Release);
    }
}
impl Backend for Provider {
    fn reboot(&mut self) -> Result<core::convert::Infallible, DeviceError> {
        ffi::reboot()
    }
    type Slot = ffi::Secondary;
    fn current_version(&mut self) -> Result<ImageVersion, DeviceError> {
        ffi::current_version()
    }
    fn secondary(&mut self) -> Result<Self::Slot, DeviceError> {
        ffi::Secondary::open()
    }
    fn update_capacity(&mut self) -> Result<u32, DeviceError> {
        ffi::Secondary::open().map(|slot| slot.update_capacity())
    }
    fn state(&mut self) -> Result<State, DeviceError> {
        ffi::state()
    }
    fn request_trial(&mut self) -> Result<(), DeviceError> {
        ffi::request_trial()
    }
    fn confirm(&mut self) -> Result<(), DeviceError> {
        ffi::confirm()
    }
}
/// Acquire the exclusive boot-control owner for trial image operations.
pub(crate) type Controller = Owner<Provider>;
pub(crate) fn open() -> Result<Controller, DeviceError> {
    if option_env!("BOOT_UPDATE_CONTROL").is_none() {
        return Err(DeviceError::Unsupported);
    }
    if TAKEN.swap(true, Ordering::AcqRel) {
        return Err(DeviceError::Busy);
    }
    Owner::new(Provider {
        _not_sync: PhantomData,
    })
}

/// Query the previous reset without opening the firmware update controller.
pub fn reset_cause() -> Result<ResetCause, DeviceError> {
    ffi::reset_cause()
}
