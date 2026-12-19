use crate::Error;
use std::{
    net::Ipv4Addr,
    num::NonZeroU32,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Offline,
    System,
    Wifi,
    Cellular,
}

#[derive(Clone, Copy)]
pub enum Config<'a> {
    Offline,
    /// Use the OS's existing IP configuration. Socket failures remain the
    /// responsibility of the protocol using it.
    System,
    Wifi {
        ssid: &'a [u8],
        password: &'a [u8],
    },
    Cellular {
        apn: &'a str,
        ingress: bool,
    },
}

impl Config<'_> {
    pub fn route(self) -> Route {
        match self {
            Self::Offline => Route::Offline,
            Self::System => Route::System,
            Self::Wifi { .. } => Route::Wifi,
            Self::Cellular { .. } => Route::Cellular,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Online { address: Option<Ipv4Addr> },
    Retrying(Error),
    Stopped,
    Failed(Error),
}

/// Egress selection is explicit at socket creation. Only System permits
/// ordinary OS routing; an owned interface requires an OS interface index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Egress {
    System,
    Interface(NonZeroU32),
}
impl Egress {
    pub fn interface_index(self) -> Option<NonZeroU32> {
        match self {
            Self::System => None,
            Self::Interface(index) => Some(index),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkState {
    pub route: Route,
    pub interface_index: Option<NonZeroU32>,
    pub status: Status,
    /// Changes on loss or replacement of an owned, usable IP route.
    pub generation: u64,
}
impl LinkState {
    pub fn ready(self) -> bool {
        matches!(self.status, Status::Online { .. })
    }
    /// Return the selected outgoing route. An addressed managed network
    /// without an interface identity remains useful for incoming traffic,
    /// but may not silently dial through the OS default route.
    pub fn egress(self) -> Result<Egress, Error> {
        match self.status {
            Status::Online { .. } => {}
            Status::Connecting => return Err(Error::unavailable()),
            Status::Retrying(error) | Status::Failed(error) => return Err(error),
            Status::Stopped => return Err(Error::closed()),
        }
        match self.route {
            Route::System => Ok(Egress::System),
            route => self
                .interface_index
                .map(Egress::Interface)
                .ok_or(Error::unsupported(route)),
        }
    }
    pub fn address(self) -> Option<Ipv4Addr> {
        match self.status {
            Status::Online { address } => address,
            _ => None,
        }
    }
}

pub trait Session {
    fn state(&self) -> LinkState;
    /// Called on the owner that opened the session, on readiness or deadline.
    fn poll(&mut self, _now: Instant) -> Result<(), Error> {
        Ok(())
    }
    fn next_service(&self) -> Option<Instant> {
        None
    }
    fn take_ingress(&self) -> bool {
        false
    }
    fn stop(&mut self) -> Result<(), Error>;

    fn wait_ready(
        &mut self,
        timeout: Duration,
        mut wait: impl FnMut(Duration),
    ) -> Result<(), Error> {
        let until = Instant::now()
            .checked_add(timeout)
            .ok_or(Error::timeout())?;
        loop {
            self.poll(Instant::now())?;
            match self.state().status {
                Status::Online { .. } => return Ok(()),
                Status::Failed(error) => return Err(error),
                Status::Stopped => return Err(Error::closed()),
                _ => {}
            }
            let now = Instant::now();
            if now >= until {
                return Err(Error::timeout());
            }
            let deadline = self.next_service().unwrap_or(until).min(until);
            wait(deadline.saturating_duration_since(now));
        }
    }
}

// The optional adapter's type is absent when the profile omits its feature.
// Dispatch owns only one route, with no box or additional execution owner.
enum Ip<W, C> {
    External(External),
    Wifi(W),
    Cellular(C),
}
impl<W: Session, C: Session> Session for Ip<W, C> {
    fn state(&self) -> LinkState {
        match self {
            Self::External(link) => link.state(),
            Self::Wifi(link) => link.state(),
            Self::Cellular(link) => link.state(),
        }
    }
    fn poll(&mut self, now: Instant) -> Result<(), Error> {
        match self {
            Self::External(link) => link.poll(now),
            Self::Wifi(link) => link.poll(now),
            Self::Cellular(link) => link.poll(now),
        }
    }
    fn next_service(&self) -> Option<Instant> {
        match self {
            Self::External(link) => link.next_service(),
            Self::Wifi(link) => link.next_service(),
            Self::Cellular(link) => link.next_service(),
        }
    }
    fn take_ingress(&self) -> bool {
        match self {
            Self::External(link) => link.take_ingress(),
            Self::Wifi(link) => link.take_ingress(),
            Self::Cellular(link) => link.take_ingress(),
        }
    }
    fn stop(&mut self) -> Result<(), Error> {
        match self {
            Self::External(link) => link.stop(),
            Self::Wifi(link) => link.stop(),
            Self::Cellular(link) => link.stop(),
        }
    }
}

struct External(bool);
impl Session for External {
    fn state(&self) -> LinkState {
        LinkState {
            route: if self.0 {
                Route::System
            } else {
                Route::Offline
            },
            interface_index: None,
            status: if self.0 {
                Status::Online { address: None }
            } else {
                Status::Stopped
            },
            generation: 0,
        }
    }
    fn stop(&mut self) -> Result<(), Error> {
        self.0 = false;
        Ok(())
    }
}

#[cfg(any(not(feature = "wifi"), not(feature = "cellular")))]
enum Unavailable {}
#[cfg(any(not(feature = "wifi"), not(feature = "cellular")))]
impl Session for Unavailable {
    fn state(&self) -> LinkState {
        match *self {}
    }
    fn stop(&mut self) -> Result<(), Error> {
        match *self {}
    }
}

/// Whether the profile includes the managed Wi-Fi adapter.
pub const fn configured(route: Route) -> bool {
    match route {
        Route::Offline | Route::System => true,
        Route::Wifi => cfg!(feature = "wifi"),
        Route::Cellular => cfg!(feature = "cellular"),
    }
}

#[cfg(feature = "wifi")]
pub use crate::wifi_link::open as open_wifi;
#[cfg(not(feature = "wifi"))]
pub fn open_wifi(
    _: &[u8],
    _: &[u8],
    _: impl Fn() + Send + Sync + 'static,
) -> Result<impl Session, Error> {
    Err::<Unavailable, _>(Error::unsupported(Route::Wifi))
}

#[cfg(feature = "cellular")]
pub use crate::cellular_link::open as open_cellular;
#[cfg(not(feature = "cellular"))]
pub fn open_cellular(
    _: &str,
    _: bool,
    _: impl Fn() + Send + Sync + 'static,
) -> Result<impl Session, Error> {
    Err::<Unavailable, _>(Error::unsupported(Route::Cellular))
}

/// Open the requested route. A failed managed connection never switches to
/// an external route implicitly. Supply a nonblocking task-context wake
/// callback for the chosen owner. Neither system nor offline needs a wake.
pub fn open(
    config: Config<'_>,
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<impl Session, Error> {
    Ok(match config {
        Config::Offline => Ip::External(External(false)),
        Config::System => Ip::External(External(true)),
        Config::Wifi { ssid, password } => Ip::Wifi(open_wifi(ssid, password, wake)?),
        Config::Cellular { apn, ingress } => Ip::Cellular(open_cellular(apn, ingress, wake)?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_route_requires_no_address_or_service_deadline() {
        let mut link = open(Config::System, || {}).ok().unwrap();
        assert!(link.state().ready());
        assert_eq!(link.state().address(), None);
        assert_eq!(link.state().egress(), Ok(Egress::System));
        assert_eq!(link.next_service(), None);
        #[cfg(not(any(feature = "wifi", feature = "cellular")))]
        assert_eq!(std::mem::size_of_val(&link), 1);
        link.stop().unwrap();
        assert!(!link.state().ready());
        assert_eq!(
            link.state().egress().unwrap_err().kind(),
            crate::ErrorKind::Closed
        );
        assert!(!open(Config::Offline, || {}).ok().unwrap().state().ready());
    }

    #[test]
    fn addressed_managed_link_requires_interface_identity_for_egress() {
        let mut state = LinkState {
            route: Route::Wifi,
            interface_index: None,
            status: Status::Online { address: None },
            generation: 1,
        };
        assert!(state.ready());
        assert_eq!(
            state.egress().unwrap_err().kind(),
            crate::ErrorKind::Unsupported
        );
        state.interface_index = NonZeroU32::new(3);
        assert_eq!(
            state.egress(),
            Ok(Egress::Interface(NonZeroU32::new(3).unwrap()))
        );
    }

    #[test]
    fn disabled_adapters_fail_explicitly() {
        #[cfg(not(feature = "wifi"))]
        assert_eq!(
            open(
                Config::Wifi {
                    ssid: b"network",
                    password: b""
                },
                || {}
            )
            .err(),
            Some(Error::unsupported(Route::Wifi))
        );
        #[cfg(not(feature = "cellular"))]
        assert_eq!(
            open(
                Config::Cellular {
                    apn: "internet",
                    ingress: true
                },
                || {}
            )
            .err(),
            Some(Error::unsupported(Route::Cellular))
        );
    }
}
