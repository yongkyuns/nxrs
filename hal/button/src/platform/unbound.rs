use crate::{Error, Event, Session};

struct Unavailable;
impl Session for Unavailable {
    fn is_finished(&self) -> bool {
        true
    }
    fn request_stop(&mut self) -> Result<(), Error> {
        Ok(())
    }
    fn join(&mut self) -> Result<(), Error> {
        Ok(())
    }
}

/// Acquire the default button; returns `Unsupported` when unbound.
pub fn open(
    _: impl FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static,
) -> Result<impl Session, Error> {
    Err::<Unavailable, _>(Error::Unsupported)
}
