use crate::{Error, LinkState, Route, Session, Status};

pub fn open(apn: &str, ingress: bool) -> Result<impl Session, Error> {
    let owner = std::thread::current();
    let link =
        cellular::connect_managed_wake(apn, ingress, move || owner.unpark()).map_err(|error| {
            match error {
                cellular::Error::Unsupported => Error::Unsupported(Route::Cellular),
                other => Error::Cellular(other),
            }
        })?;
    Ok(Managed(link))
}

struct Managed<L>(L);
impl<L: cellular::Session> Session for Managed<L> {
    fn state(&self) -> LinkState {
        let state = self.0.state();
        let status = match state.status {
            cellular::Status::Connecting => Status::Connecting,
            cellular::Status::Online { address } => Status::Online {
                address: Some(address),
            },
            cellular::Status::Retrying(error) => Status::Retrying(Error::Cellular(error)),
            cellular::Status::Stopped => Status::Stopped,
            cellular::Status::Failed(error) => Status::Failed(Error::Cellular(error)),
        };
        LinkState {
            status,
            generation: u64::from(state.generation),
        }
    }

    fn take_ingress(&self) -> bool {
        self.0.take_ingress()
    }

    fn stop(&mut self) -> Result<(), Error> {
        self.0.stop().map_err(Error::Cellular)
    }
}
