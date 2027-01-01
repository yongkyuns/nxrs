use crate::{DeviceError, Led, LedSet};
struct UnconfiguredLed;

impl Led for UnconfiguredLed {
    fn supported(&self) -> LedSet {
        LedSet::default()
    }
    fn set(&mut self, _index: u8, _on: bool) -> Result<(), DeviceError> {
        Err(DeviceError::Unsupported)
    }
}

/// Acquire the default LED set; returns `Unsupported` without a configured provider.
pub fn open() -> Result<impl Led, DeviceError> {
    Err::<UnconfiguredLed, _>(DeviceError::Unsupported)
}
