//! Typed LED capability, without descriptors, paths or native request values.
#![forbid(unsafe_code)]

/// Failures reported by this capability's providers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceError {
    /// The requested device or operation is unsupported by the selected profile.
    Unsupported,
    /// The resource is already acquired or an incompatible operation is active.
    Busy,
    /// The operation or source progress exceeded its allowed deadline.
    Timeout,
    /// The device or bounded storage cannot accept additional data.
    Full,
    /// Native device access or cleanup failed.
    Io,
    /// The device returned invalid data or the requested settings are invalid.
    InvalidData,
}

pub trait Sealed {}

/// The permanent identity of the configured LED set. Names and aliases share
/// this object; opening it acquires exclusive control until the handle drops.
pub trait Device: Sealed + Sync {
    /// Return the canonical profile device ID.
    fn id(&self) -> &'static str;
    /// Acquire exclusive control. Returns `Busy` while another handle is open.
    fn open(&'static self) -> Result<impl Led + Send + 'static, DeviceError>;
}

/// Supported logical LED indices. Each set bit identifies a supported index.
///
/// # Examples
///
/// ```
/// use led::LedSet;
///
/// let supported = LedSet::from_bits(0b101);
/// assert!(supported.contains(0));
/// assert!(!supported.contains(1));
/// assert!(supported.contains(2));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LedSet(u32);

impl LedSet {
    /// Create a set from a 32-bit mask of logical indices.
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }
    /// Return the supported-index mask.
    pub const fn bits(self) -> u32 {
        self.0
    }
    /// Return whether the index is supported. Indices above 31 return false.
    pub const fn contains(self, index: u8) -> bool {
        index < 32 && (self.0 & (1u32 << index)) != 0
    }

    /// Reject out-of-range indices before shifting or entering a driver.
    pub fn validate(self, index: u8) -> Result<(), DeviceError> {
        if index >= 32 {
            Err(DeviceError::InvalidData)
        } else if !self.contains(index) {
            Err(DeviceError::Unsupported)
        } else {
            Ok(())
        }
    }
}

/// Synchronous LED controls. No worker, queue or allocation is required by this
/// contract. Execution time still depends on the selected provider/driver.
/// `open()` exclusively acquires the configured LED set until the owner drops.
/// Dropping a resource does not promise to turn the LEDs off.
pub trait Led {
    /// Return the supported index mask for this open device.
    fn supported(&self) -> LedSet;
    /// Set the logical output state synchronously.
    ///
    /// # Errors
    ///
    /// Returns `InvalidData` for indices above 31, `Unsupported` for absent
    /// indices, or a device error if the operation fails.
    fn set(&mut self, index: u8, on: bool) -> Result<(), DeviceError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_preserve_holes_and_high_bit_without_invalid_shifts() {
        let set = LedSet::from_bits(0x8000_0005);
        assert_eq!(set.bits(), 0x8000_0005);
        for index in [0, 2, 31] {
            assert_eq!(set.validate(index), Ok(()));
        }
        assert_eq!(set.validate(1), Err(DeviceError::Unsupported));
        for index in [32, 255] {
            assert!(!set.contains(index));
            assert_eq!(set.validate(index), Err(DeviceError::InvalidData));
        }
        assert_eq!(LedSet::default().validate(0), Err(DeviceError::Unsupported));
    }
}
