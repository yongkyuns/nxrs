#[cfg(feature = "playback")]
#[allow(
    unused_imports,
    reason = "Unbound also supplies the secondary fallback in configured catalogues."
)]
pub use crate::playback::construction as playback;
use crate::{AppliedConfig, Config, DeviceError, Event, Session, api::Unconfigured};
struct SelectedDevice(&'static str);
static PRIMARY: SelectedDevice = SelectedDevice("primary");
static SECONDARY: SelectedDevice = SelectedDevice("secondary");
impl crate::api::Sealed for SelectedDevice {}
impl crate::Device for SelectedDevice {
    fn id(&self) -> &'static str {
        self.0
    }
    fn default_config(&self) -> Result<Config, DeviceError> {
        Err(DeviceError::Unsupported)
    }
    fn resolve(&self, _: Config) -> Result<AppliedConfig, DeviceError> {
        Err(DeviceError::Unsupported)
    }
    fn open<S: FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static>(
        &'static self,
        _: Config,
        _: S,
    ) -> Result<(impl Session + Send + 'static, AppliedConfig), DeviceError> {
        Err::<(Unconfigured, AppliedConfig), _>(DeviceError::Unsupported)
    }
}
/// Default named IMU accessors for an unbound catalogue.
pub mod devices {
    /// Return the canonical unavailable primary IMU instance.
    pub fn primary_imu() -> &'static impl crate::Device {
        &super::PRIMARY
    }
    /// Return the canonical unavailable secondary IMU instance.
    pub fn secondary() -> &'static impl crate::Device {
        &super::SECONDARY
    }
}
