//! Reset diagnostics, boot state and slot mapping through the native MCUboot SDK.
use crate::{DeviceError, ResetCause, State};
use core::ffi::{c_int, CStr};
use core::ptr::NonNull;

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
unsafe extern "C" {
    fn boot_reset_cause() -> c_int;
    fn up_systemreset() -> !;
    fn flash_area_id_from_image_slot(slot: c_int) -> c_int;
    fn flash_area_open(id: u8, area: *mut *const FlashArea) -> c_int;
    fn flash_area_close(area: *const FlashArea);
    fn flash_area_align(area: *const FlashArea) -> u32;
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

/// The native boot map selects the authorized device and metadata geometry.
/// The flash HAL owns opening and accessing that device through Rust std.
pub(super) struct MappedArea {
    pub path: &'static str,
    pub capacity: u32,
    pub alignment: u32,
}

pub(super) fn mapped_area(slot: c_int) -> Result<MappedArea, DeviceError> {
    // SAFETY: the enclosing provider holds the exclusive synchronous SDK
    // lease. The SDK descriptors and their configured path strings are static.
    unsafe {
        let id = u8::try_from(flash_area_id_from_image_slot(slot))
            .map_err(|_| DeviceError::Unsupported)?;
        let mut area = core::ptr::null();
        result(flash_area_open(id, &mut area))?;
        let area = NonNull::new(area.cast_mut()).ok_or(DeviceError::InvalidState)?;
        let result = (|| {
            let capacity = area.as_ref().size;
            let alignment = flash_area_align(area.as_ptr());
            let path = area.as_ref().path;
            if path.is_null() || capacity == 0 || !alignment.is_power_of_two() || alignment > 256 {
                return Err(DeviceError::InvalidState);
            }
            let path = CStr::from_ptr(path)
                .to_str()
                .map_err(|_| DeviceError::InvalidState)?;
            Ok(MappedArea {
                path,
                capacity,
                alignment,
            })
        })();
        // Close the SDK descriptor before opening the flash HAL's File.
        flash_area_close(area.as_ptr());
        result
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
    if value == 0 {
        Ok(())
    } else {
        Err(DeviceError::Io)
    }
}
