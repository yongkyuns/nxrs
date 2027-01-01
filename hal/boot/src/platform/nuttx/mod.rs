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
    /// Acquire the requested slot through the flash HAL using the native map.
    fn slot(&self, slot: core::ffi::c_int) -> Result<(impl Partition, u32), DeviceError> {
        let area = ffi::mapped_area(slot)?;
        let partition = flash::construction::open_mapped(area.path, area.capacity)
            .map_err(staging::flash_error)?;
        // The MTD's full program block may be larger than the bootloader's
        // metadata alignment. Payload padding follows the former, while the
        // trailer format is determined by the latter.
        if !partition
            .geometry()
            .program_size
            .is_multiple_of(area.alignment)
        {
            return Err(DeviceError::InvalidState);
        }
        Ok((partition, ffi::trailer_size(area.alignment)))
    }
}
impl Backend for Provider {
    fn reboot(&mut self) -> Result<core::convert::Infallible, DeviceError> {
        ffi::reboot()
    }
    fn current_version(&mut self) -> Result<ImageVersion, DeviceError> {
        let (mut primary, _) = self.slot(0)?;
        let mut header = [0_u8; 32];
        primary.read(0, &mut header).map_err(staging::flash_error)?;
        if header[..4] != [0x3d, 0xb8, 0xf3, 0x96] {
            return Err(DeviceError::InvalidState);
        }
        Ok(ImageVersion {
            major: header[20],
            minor: header[21],
            revision: u16::from_le_bytes(header[22..24].try_into().unwrap()),
            build: u32::from_le_bytes(header[24..28].try_into().unwrap()),
        })
    }
    fn update_capacity(&mut self) -> Result<u32, DeviceError> {
        let (partition, trailer) = self.slot(1)?;
        staging::payload_capacity(partition.geometry(), trailer)
    }
    fn stage_update(
        &mut self,
        source: &mut dyn std::io::Read,
        length: u32,
    ) -> Result<(), DeviceError> {
        let (mut partition, trailer) = self.slot(1)?;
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
