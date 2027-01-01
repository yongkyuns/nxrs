use crate::{
    control::{Backend, Owner},
    staging, DeviceError, ImageVersion, ResetCause, State,
};
use core::cell::Cell;
use core::marker::PhantomData;
use core::sync::atomic::{AtomicBool, Ordering};
use flash::Partition;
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
impl Provider {
    /// Acquire the profile's inactive raw partition via the MCUboot flash map.
    fn secondary(&self) -> Result<(ffi::Secondary, u32), DeviceError> {
        let partition = ffi::Secondary::open()?;
        let trailer = ffi::trailer_size(partition.geometry().program_size);
        Ok((partition, trailer))
    }
}
impl Backend for Provider {
    fn reboot(&mut self) -> Result<core::convert::Infallible, DeviceError> {
        ffi::reboot()
    }
    fn current_version(&mut self) -> Result<ImageVersion, DeviceError> {
        ffi::current_version()
    }
    fn update_capacity(&mut self) -> Result<u32, DeviceError> {
        let (partition, trailer) = self.secondary()?;
        staging::payload_capacity(partition.geometry(), trailer)
    }
    fn stage_update(
        &mut self,
        source: &mut dyn std::io::Read,
        length: u32,
    ) -> Result<(), DeviceError> {
        let (mut partition, trailer) = self.secondary()?;
        staging::copy(&mut partition, trailer, source, length)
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
