use crate::{Error, LinkState, Route, Session, Status, WifiAuth};
use std::{num::NonZeroU32, time::Instant};

/// Open the selected Wi-Fi association with the supplied network credentials and wake callback.
pub fn open(
    ssid: &[u8],
    auth: WifiAuth<'_>,
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<impl Session, Error> {
    let id = crate::ip::session_id()?;
    let ssid = wifi::Ssid::new(ssid).map_err(invalid)?;
    let credentials = match auth {
        WifiAuth::Open => wifi::Credentials::Open,
        WifiAuth::Wpa2Personal(password) => {
            let password =
                std::str::from_utf8(password).map_err(|_| invalid(wifi::Error::InvalidConfig))?;
            wifi::Credentials::Wpa2Personal(wifi::Passphrase::new(password).map_err(invalid)?)
        }
    };
    wifi::open_station(ssid, credentials, wake)
        .map(|link| Managed(link, id))
        .map_err(|error| match error {
            wifi::Error::Unsupported => Error::unsupported(Route::Wifi),
            other => Error::wifi(wifi::ReconnectError::Device(other)),
        })
}

fn invalid(error: wifi::Error) -> Error {
    Error::wifi(wifi::ReconnectError::Device(error))
}

struct Managed<S>(S, NonZeroU32);
impl<S: wifi::Station> Session for Managed<S> {
    fn state(&self) -> LinkState {
        let state = self.0.state();
        LinkState {
            route: Route::Wifi,
            interface_index: state.interface_index,
            generation: state.generation,
            session: self.1,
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_protected_credentials_fail_before_opening_the_radio() {
        for password in [&b""[..], b"1234567", &[0xff; 8], &[0; 8]] {
            let error = open(b"test", WifiAuth::Wpa2Personal(password), || {})
                .err()
                .unwrap();
            assert_eq!(error.kind(), crate::ErrorKind::InvalidConfig);
        }
    }
}
