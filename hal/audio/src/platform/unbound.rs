use crate::{
    Block, Capture, DeviceError, Event, Frame, OrderedError, OrderedStream, Stream,
    SAMPLES_PER_BLOCK,
};
use std::time::Instant;

/// Acquire the default synchronous microphone; returns `Unsupported` without a configured
/// provider.
pub fn open() -> Result<impl Capture, DeviceError> {
    Err::<Unavailable, _>(DeviceError::Unsupported)
}

/// Whether this build admits native microphone capture.
pub const AVAILABLE: bool = false;

/// Start default latest-value capture; returns `Unsupported` without a configured provider.
pub fn stream() -> Result<impl Stream, DeviceError> {
    Err::<Unavailable, _>(DeviceError::Unsupported)
}

/// Start default ordered capture; returns `Unsupported` without a configured provider.
pub fn ordered(
    _: impl for<'a> FnMut(Event<'a>) -> messaging::DeliveryResult<Event<'a>> + Send + 'static,
) -> Result<impl OrderedStream, DeviceError> {
    Err::<Unavailable, _>(DeviceError::Unsupported)
}

struct Unavailable;

impl Capture for Unavailable {
    fn read(&mut self, _: Instant, _: &mut [i16; SAMPLES_PER_BLOCK]) -> Result<Frame, DeviceError> {
        Err(DeviceError::Unsupported)
    }

    fn stop(&mut self, _: Instant) -> Result<(), DeviceError> {
        Err(DeviceError::Unsupported)
    }
}

impl Stream for Unavailable {
    fn take(&mut self) -> Result<Option<Block>, DeviceError> {
        Err(DeviceError::Unsupported)
    }

    fn stop(&mut self) -> Result<(), DeviceError> {
        Err(DeviceError::Unsupported)
    }
}

impl OrderedStream for Unavailable {
    fn request_stop(&mut self) {}
    fn is_finished(&self) -> bool {
        true
    }
    fn join(&mut self) -> Result<(), OrderedError> {
        Err(OrderedError::Retirement(DeviceError::Unsupported))
    }
}
