//! Reset diagnostics, trial and confirmation control. The bootloader owns
//! image authentication and recovery. Confirm only after application health checks.
#![deny(unsafe_code)]

/// Bootloader image selection and trial-confirmation state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// The executing image will be retained on reset.
    Stable,
    /// A staged image is requested for a trial on reset.
    Pending,
    /// The executing trial will revert on reset unless confirmed.
    Trial,
}

/// Failures while opening or operating boot control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceError {
    /// The requested device or operation is unsupported by the selected profile.
    Unsupported,
    /// The resource is already acquired or an incompatible operation is active.
    Busy,
    /// Native device access or cleanup failed.
    Io,
    /// The current hardware or lifecycle state does not permit the operation.
    InvalidState,
    /// The image length or requested update input is invalid.
    InvalidInput,
    /// The inactive image slot cannot fit the requested update.
    Capacity,
}

/// Hardware-reported cause of the most recent reset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetCause {
    /// The hardware may group power-on with other full chip resets.
    ChipReset,
    /// Supply voltage fell below the hardware brownout threshold.
    Brownout,
    /// Software requested a reset.
    Software,
    /// An external reset pin was asserted.
    ExternalPin,
    /// Reset or wake associated with a low-power state.
    LowPower,
    /// Main watchdog reset.
    MainWatchdog,
    /// RTC watchdog reset.
    RtcWatchdog,
    /// The provider could not classify the reset cause.
    Unknown,
}

/// Version of the authenticated running image, reported by its boot provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageVersion {
    /// Major image version.
    pub major: u8,
    /// Minor image version.
    pub minor: u8,
    /// Image revision number.
    pub revision: u16,
    /// Image build number.
    pub build: u32,
}

impl ImageVersion {
    /// Fixed MCUboot version representation, independent of CPU endianness.
    pub fn bytes(self) -> [u8; 8] {
        let revision = self.revision.to_le_bytes();
        let build = self.build.to_le_bytes();
        [
            self.major,
            self.minor,
            revision[0],
            revision[1],
            build[0],
            build[1],
            build[2],
            build[3],
        ]
    }
}

/// One exclusive boot-control owner. Requests apply on the next reset, without
/// asserting that the staged image is authentic; the bootloader checks that.
pub trait Control {
    /// Reset only after a complete staged image has been admitted for trial.
    /// This never changes hardware protection or provisioning settings.
    fn reboot(&mut self) -> Result<core::convert::Infallible, DeviceError> {
        Err(DeviceError::Unsupported)
    }
    /// Reset into the confirmed primary image only after reading Stable.
    fn reboot_confirmed(&mut self) -> Result<core::convert::Infallible, DeviceError> {
        Err(DeviceError::Unsupported)
    }
    /// Read the bootloader's current image trial or confirmation state.
    fn state(&mut self) -> Result<State, DeviceError>;
    /// Read the running image's authenticated version from the active slot.
    fn current_version(&mut self) -> Result<ImageVersion, DeviceError> {
        Err(DeviceError::Unsupported)
    }
    /// Inactive-slot data capacity, excluding boot metadata; no erase or write.
    fn update_capacity(&mut self) -> Result<u32, DeviceError> {
        Err(DeviceError::Unsupported)
    }
    /// Stream exactly `length` bytes to the inactive image destination,
    /// preserving boot metadata. The provider owns the storage operations and
    /// verifies writes using bounded scratch space.
    /// The source must end at `length`; any failure poisons this owner. This
    /// does not authenticate, activate or reboot. The same owner must request
    /// a trial after successful staging.
    fn stage_update(
        &mut self,
        source: &mut dyn std::io::Read,
        length: u32,
    ) -> Result<(), DeviceError>;
    /// Admit only an image successfully staged by this owner. A reopened owner
    /// must stage again before requesting trial.
    fn request_trial(&mut self) -> Result<(), DeviceError>;
    /// Call only after the application has passed its startup health policy.
    fn confirm(&mut self) -> Result<(), DeviceError>;
}

cfg_if::cfg_if! {
    if #[cfg(any(boot_update_control, test))] {
        mod control;
        mod staging;
    }
}
#[cfg(not(boot_update_control))]
mod unavailable;
mod platform;
pub use platform::reset_cause;

/// Acquire exclusive control of the current boot state.
pub fn open() -> Result<impl Control, DeviceError> {
    platform::open()
}

/// Retains the exclusive boot owner after verified staging. This token can be
/// handed to the application after transport retirement without reopening or
/// repeating storage writes.
pub struct Staged(platform::Controller);

/// Stream an exact signed container to the inactive image destination. The
/// transport supplies a bounded reader; the provider qualifies concurrent
/// storage and transport progress.
pub fn stage(source: &mut dyn std::io::Read, length: u32) -> Result<Staged, DeviceError> {
    let mut controller = platform::open()?;
    controller.stage_update(source, length)?;
    Ok(Staged(controller))
}

impl Staged {
    /// Admit the verified inactive image after the application joins its owners.
    pub fn request_trial(&mut self) -> Result<(), DeviceError> {
        self.0.request_trial()
    }

    /// Reset after admitting the staged image for trial.
    pub fn reboot(&mut self) -> Result<core::convert::Infallible, DeviceError> {
        self.0.reboot()
    }
}

impl From<DeviceError> for std::io::Error {
    fn from(error: DeviceError) -> Self {
        use std::io::ErrorKind;
        match error {
            DeviceError::Unsupported => ErrorKind::Unsupported,
            DeviceError::Busy => ErrorKind::WouldBlock,
            DeviceError::InvalidInput | DeviceError::Capacity => ErrorKind::InvalidInput,
            DeviceError::InvalidState | DeviceError::Io => ErrorKind::Other,
        }
        .into()
    }
}
