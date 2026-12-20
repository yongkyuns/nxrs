use crate::{Error, LinkState, Route, Session, Status};
use std::time::Instant;

pub fn open(
    ssid: &[u8],
    password: &[u8],
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<impl Session, Error> {
    wifi::open_station(ssid, password, wake)
        .map(Managed)
        .map_err(|error| match error {
            wifi::Error::Unsupported => Error::unsupported(Route::Wifi),
            other => Error::wifi(wifi::ReconnectError::Device(other)),
        })
}

struct Managed<S>(S);
impl<S: wifi::Station> Session for Managed<S> {
    fn state(&self) -> LinkState {
        let state = self.0.state();
        LinkState {
            route: Route::Wifi,
            interface_index: state.interface_index,
            generation: state.generation,
            status: match state.status {
                wifi::StationStatus::Connecting => Status::Connecting,
                wifi::StationStatus::Online => Status::Online { address: None },
                wifi::StationStatus::Stopped => Status::Stopped,
                wifi::StationStatus::Failed(error) => Status::Failed(Error::wifi(error)),
            },
        }
    }
    fn poll(&mut self, now: Instant) -> Result<(), Error> {
        self.0.poll(now).map_err(Error::wifi)
    }
    fn next_service(&self) -> Option<Instant> {
        self.0.next_service()
    }
    fn stop(&mut self) -> Result<(), Error> {
        self.0.stop().map_err(Error::wifi)
    }
}
