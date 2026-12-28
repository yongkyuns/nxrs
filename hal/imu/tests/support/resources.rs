//! Lifecycle witnesses explicitly include both production resource adapters.
use super::{DeviceError, Observed, Trace};

#[path = "../../../../platform/device/src/nuttx/imu_resources/i2c.rs"]
mod i2c;
#[path = "../../../../platform/device/src/nuttx/imu_resources/spi.rs"]
mod spi;

// The register model completes hardware transitions immediately. Native timing
// is exercised by the target fixture, while these tests exercise ownership.
pub(super) struct Delay;
impl embedded_hal::delay::DelayNs for Delay {
    fn delay_ns(&mut self, _: u32) {}
}
pub(super) use i2c::{open as open_i2c, Bus};
pub(super) use spi::{open as open_spi, Device as Spi};
