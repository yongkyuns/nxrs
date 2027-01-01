//! Reset diagnostics and synchronous MCUboot SDK bindings. The SDK manages its
//! native flash resources within each call. One Rust owner excludes concurrent calls.
use crate::{DeviceError, ImageVersion, ResetCause, State};
use core::ffi::c_int;
use core::ptr::NonNull;
use flash::{Geometry, Partition};

// Private pinned SDK layouts, checked by the target-header ABI witness.
#[repr(C)]
struct FlashArea {
    id: u8,
    device: u8,
    padding: u16,
    offset: u32,
    size: u32,
    path: *const core::ffi::c_char,
}
#[repr(C)]
struct Sector {
    offset: u32,
    size: u32,
}

unsafe extern "C" {
    fn boot_reset_cause() -> c_int;
    fn up_systemreset() -> !;
    fn flash_area_id_from_image_slot(slot: c_int) -> c_int;
    fn flash_area_open(id: u8, area: *mut *const FlashArea) -> c_int;
    fn flash_area_close(area: *const FlashArea);
    fn flash_area_align(area: *const FlashArea) -> u32;
    fn flash_area_get_sector(area: *const FlashArea, offset: i64, sector: *mut Sector) -> c_int;
    fn flash_area_erase(area: *const FlashArea, offset: u32, length: u32) -> c_int;
    fn flash_area_write(area: *const FlashArea, offset: u32, data: *const u8, length: u32)
        -> c_int;
    fn flash_area_read(area: *const FlashArea, offset: u32, data: *mut u8, length: u32) -> c_int;
    fn boot_trailer_sz(alignment: u32) -> u32;
    fn boot_swap_type_multi(image: c_int) -> c_int;
    fn boot_set_pending_multi(image: c_int, permanent: c_int) -> c_int;
    fn boot_set_confirmed_multi(image: c_int) -> c_int;
}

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

pub(super) fn reboot() -> Result<core::convert::Infallible, DeviceError> {
    // SAFETY: NuttX's noreturn reset entry; the owner checks the required boot state.
    unsafe { up_systemreset() }
}

pub(super) fn current_version() -> Result<ImageVersion, DeviceError> {
    let mut header = [0_u8; 32];
    // SAFETY: the exclusive boot owner retains the static flash descriptor
    // until the bounded synchronous header read has returned.
    unsafe {
        let id =
            u8::try_from(flash_area_id_from_image_slot(0)).map_err(|_| DeviceError::Unsupported)?;
        let mut area = core::ptr::null();
        result(flash_area_open(id, &mut area))?;
        let area = NonNull::new(area.cast_mut()).ok_or(DeviceError::InvalidState)?;
        let read = result(flash_area_read(
            area.as_ptr(),
            0,
            header.as_mut_ptr(),
            header.len() as u32,
        ));
        flash_area_close(area.as_ptr());
        read?;
    }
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

/// The MCUboot flash map owns slot selection and native direct access. Expose
/// its inactive area through the same raw NOR contract used by other consumers.
pub(crate) struct Secondary {
    area: NonNull<FlashArea>,
    geometry: Geometry,
}
impl Secondary {
    pub(super) fn open() -> Result<Self, DeviceError> {
        let mut area = core::ptr::null();
        // SAFETY: the enclosing provider holds the exclusive synchronous SDK
        // lease. The SDK supplies a static descriptor, retained until close.
        unsafe {
            let id = u8::try_from(flash_area_id_from_image_slot(1))
                .map_err(|_| DeviceError::Unsupported)?;
            result(flash_area_open(id, &mut area))?;
            let area = NonNull::new(area.cast_mut()).ok_or(DeviceError::InvalidState)?;
            let mut partition = Self {
                area,
                geometry: Geometry {
                    capacity: area.as_ref().size,
                    program_size: 0,
                    erase_size: 0,
                },
            };
            let mut sector = Sector { offset: 0, size: 0 };
            result(flash_area_get_sector(area.as_ptr(), 0, &mut sector))?;
            let alignment = flash_area_align(area.as_ptr());
            if sector.offset != 0
                || !sector.size.is_power_of_two()
                || !partition.geometry.capacity.is_multiple_of(sector.size)
                || !alignment.is_power_of_two()
                || alignment > 256
                || sector.size < alignment
            {
                return Err(DeviceError::InvalidState);
            }
            partition.geometry.program_size = alignment;
            partition.geometry.erase_size = sector.size;
            Ok(partition)
        }
    }
}
impl Drop for Secondary {
    fn drop(&mut self) {
        // SAFETY: exactly one successful SDK open; synchronous operations have joined.
        unsafe {
            flash_area_close(self.area.as_ptr());
        }
    }
}
impl Partition for Secondary {
    fn geometry(&self) -> Geometry {
        self.geometry
    }
    fn read(&mut self, offset: u32, data: &mut [u8]) -> Result<(), flash::Error> {
        let length = self.geometry.check_range(offset, data.len(), 1)?;
        if length == 0 {
            return Ok(());
        }
        // SAFETY: exclusive borrowed output covers the checked inactive-slot range.
        flash_result(unsafe {
            flash_area_read(self.area.as_ptr(), offset, data.as_mut_ptr(), length)
        })
    }
    fn program(&mut self, offset: u32, data: &[u8]) -> Result<(), flash::Error> {
        let length = self
            .geometry
            .check_range(offset, data.len(), self.geometry.program_size)?;
        if length == 0 {
            return Ok(());
        }
        // SAFETY: borrowed buffer covers the checked aligned inactive-slot range.
        flash_result(unsafe { flash_area_write(self.area.as_ptr(), offset, data.as_ptr(), length) })
    }
    fn erase(&mut self, offset: u32, length: u32) -> Result<(), flash::Error> {
        let length =
            self.geometry
                .check_range(offset, length as usize, self.geometry.erase_size)?;
        if length == 0 {
            return Ok(());
        }
        // SAFETY: checked whole-sector range within the inactive slot.
        flash_result(unsafe { flash_area_erase(self.area.as_ptr(), offset, length) })
    }
}

pub(super) fn trailer_size(alignment: u32) -> u32 {
    // SAFETY: the partition provider has validated the MCUboot program alignment.
    unsafe { boot_trailer_sz(alignment) }
}

// Public MCUboot enum values, checked against target headers by the SDK witness.
pub(super) fn state() -> Result<State, DeviceError> {
    // SAFETY: the provider holds the exclusive SDK lease; image zero is selected
    // by the single-image product configuration. There are no retained callbacks.
    match unsafe { boot_swap_type_multi(0) } {
        1 => Ok(State::Stable),
        2 => Ok(State::Pending),
        4 => Ok(State::Trial),
        value if value < 0 => Err(DeviceError::Io),
        _ => Err(DeviceError::InvalidState),
    }
}
pub(super) fn request_trial() -> Result<(), DeviceError> {
    // SAFETY: exclusive synchronous SDK operation; permanent confirmation is off.
    result(unsafe { boot_set_pending_multi(0, 0) })
}
pub(super) fn confirm() -> Result<(), DeviceError> {
    // SAFETY: exclusive synchronous SDK operation; the Rust controller admits
    // this only for an executing trial image, after caller-established health.
    result(unsafe { boot_set_confirmed_multi(0) })
}
fn result(value: c_int) -> Result<(), DeviceError> {
    flash_result(value).map_err(crate::staging::flash_error)
}
fn flash_result(value: c_int) -> Result<(), flash::Error> {
    if value == 0 {
        Ok(())
    } else {
        Err(flash::Error::Io)
    }
}
