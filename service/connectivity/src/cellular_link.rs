use crate::{Error, LinkState, Route, Session, Status};
use std::num::NonZeroU32;

/// Open the selected cellular link with the APN and optional ingress wake notifications.
pub fn open(
    apn: &str,
    ingress: bool,
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<impl Session, Error> {
    let id = crate::ip::session_id()?;
    let link = cellular::connect_managed_wake(apn, ingress, wake).map_err(|error| match error {
        cellular::Error::Unsupported => Error::unsupported(Route::Cellular),
        other => Error::cellular(other),
    })?;
    Ok(Managed(link, id))
}

struct Managed<L>(L, NonZeroU32);
impl<L: cellular::Session> Session for Managed<L> {
    fn state(&self) -> LinkState {
        let state = self.0.state();
        let status = match state.status {
            cellular::Status::Connecting => Status::Connecting,
            cellular::Status::Online { address } => Status::Online {
                address: Some(address),
            },
            cellular::Status::Retrying(error) => Status::Retrying(Error::cellular(error)),
            cellular::Status::Stopped => Status::Stopped,
            cellular::Status::Failed(error) => Status::Failed(Error::cellular(error)),
        };
        LinkState {
            route: Route::Cellular,
            interface_index: state.interface_index,
            status,
            generation: u64::from(state.generation),
            session: self.1,
        }
    }

    fn take_ingress(&self) -> bool {
        self.0.take_ingress()
    }

    fn stop(&mut self) -> Result<(), Error> {
        self.0.stop().map_err(Error::cellular)
    }
}
