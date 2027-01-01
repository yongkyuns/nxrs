use crate::Error;
use std::{
    net::Ipv4Addr,
    num::NonZeroU32,
    time::{Duration, Instant},
};

/// Link type used for IP route selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Explicitly disable IP connectivity.
    Offline,
    /// Use the operating system's existing route configuration.
    System,
    /// Managed Wi-Fi route.
    Wifi,
    /// Managed cellular route.
    Cellular,
}

/// Credentials for a managed Wi-Fi association.
#[derive(Clone, Copy)]
pub enum WifiAuth<'a> {
    /// Open-network association.
    Open,
    /// WPA2 Personal passphrase bytes supplied by the caller.
    Wpa2Personal(&'a [u8]),
}

/// Requested connection mode and application-supplied network settings.
#[derive(Clone, Copy)]
pub enum Config<'a> {
    /// Create a connection owner with no active IP route.
    Offline,
    /// Use the OS's existing IP configuration. Socket failures remain the
    /// responsibility of the protocol using it.
    System,
    /// Manage association to a specified wireless network.
    Wifi {
        /// SSID bytes identifying the desired network.
        ssid: &'a [u8],
        /// Authentication information for the selected network.
        auth: WifiAuth<'a>,
    },
    /// Maintain both Wi-Fi and cellular route candidates.
    WifiCellular {
        /// SSID bytes identifying the desired network.
        ssid: &'a [u8],
        /// Authentication information for the selected network.
        auth: WifiAuth<'a>,
        /// Cellular access point name used to establish the data link.
        apn: &'a str,
        /// Whether to wake for cellular incoming packet progress.
        ingress: bool,
    },
    /// Manage a cellular connection.
    Cellular {
        /// Cellular access point name used to establish the data link.
        apn: &'a str,
        /// Whether to wake for cellular incoming packet progress.
        ingress: bool,
    },
}

impl Config<'_> {
    /// Return the route selected by this configuration, preferring Wi-Fi for dual-link
    /// settings.
    pub fn route(self) -> Route {
        match self {
            Self::Offline => Route::Offline,
            Self::System => Route::System,
            Self::Wifi { .. } | Self::WifiCellular { .. } => Route::Wifi,
            Self::Cellular { .. } => Route::Cellular,
        }
    }
}

/// Retained lifecycle status of a connection route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Network association or negotiation is in progress.
    Connecting,
    /// The route is ready for IP traffic subject to route admission.
    Online {
        /// Reported IPv4 address, or `None` for an OS-managed route.
        address: Option<Ipv4Addr>,
    },
    /// The link is down and the provider is attempting recovery.
    Retrying(Error),
    /// The connection session has stopped.
    Stopped,
    /// Terminal provider failure.
    Failed(Error),
}

/// Observed route, interface identity, lifecycle and route generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkState {
    /// Network bearer corresponding to the observation.
    pub route: Route,
    /// Native network interface number, when available.
    pub interface_index: Option<NonZeroU32>,
    /// Current route lifecycle status.
    pub status: Status,
    /// Changes on loss or replacement of an owned, usable IP route.
    pub generation: u64,
    pub(crate) session: NonZeroU32,
}

/// Unique for the running program. Exhaustion refuses new sessions instead of
/// reusing a retired identity. Only opening a route touches this counter.
pub(crate) fn session_id() -> Result<NonZeroU32, Error> {
    crate::next_session_id().ok_or_else(Error::unavailable)
}

/// Explicit permission to use configured bearers. System is OS-managed with
/// unknown cost; Wi-Fi cost is also unknown. Cellular is treated as metered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoutePolicy {
    /// Permit only Wi-Fi routes.
    WifiOnly,
    /// Permit Wi-Fi and the operating system's existing route configuration.
    WifiOrSystem,
    /// Permit all explicitly configured usable routes, including metered cellular.
    AnyConfigured,
}

impl RoutePolicy {
    fn permits(self, route: Route) -> bool {
        match route {
            Route::Offline => false,
            Route::Wifi => true,
            Route::System => self != Self::WifiOnly,
            Route::Cellular => self == Self::AnyConfigured,
        }
    }
}

/// One admitted, addressed route. Compare with a fresh admission before
/// progressing pending or active connections. Equality includes the lifetime,
/// generation, interface and reported address, not merely the interface index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdmittedRoute {
    route: Route,
    interface_index: Option<NonZeroU32>,
    address: Option<Ipv4Addr>,
    session: NonZeroU32,
    generation: u64,
}

impl AdmittedRoute {
    /// Return the admitted route type.
    pub fn route(self) -> Route {
        self.route
    }
    /// Return the IPv4 address reported during admission.
    pub fn address(self) -> Option<Ipv4Addr> {
        self.address
    }
    /// Return the native interface index for a managed route, if available.
    pub fn interface_index(self) -> Option<NonZeroU32> {
        self.interface_index
    }
}

/// At most two configured links. Obtain it once per service turn so each
/// operation selects from the same observations, without extra provider locks.
#[derive(Clone, Copy)]
pub struct Routes([Option<LinkState>; 2]);

impl Routes {
    /// Iterate over configured route snapshots in preference order.
    pub fn states(&self) -> impl Iterator<Item = LinkState> + '_ {
        self.0.iter().flatten().copied()
    }

    /// Select the first permitted route with usable interface identity and retained readiness.
    pub fn admit(&self, policy: RoutePolicy) -> Option<AdmittedRoute> {
        let state = self
            .states()
            .find(|state| policy.permits(state.route) && state.bindable())?;
        Some(AdmittedRoute {
            route: state.route,
            interface_index: if state.route == Route::System {
                None
            } else {
                state.interface_index
            },
            address: state.address(),
            session: state.session,
            generation: state.generation,
        })
    }
}

impl LinkState {
    /// Whether the route reports online status.
    pub fn ready(self) -> bool {
        matches!(self.status, Status::Online { .. })
    }
    /// An addressed managed network without an interface identity remains
    /// useful for incoming traffic but cannot silently dial via the OS route.
    pub fn bindable(self) -> bool {
        self.ready()
            && match self.route {
                Route::Offline => false,
                Route::System => true,
                _ => self.interface_index.is_some(),
            }
    }
    /// Return the address reported by the online route, if available.
    pub fn address(self) -> Option<Ipv4Addr> {
        match self.status {
            Status::Online { address } => address,
            _ => None,
        }
    }
}

/// Caller-owned IP connectivity lifecycle and route admission interface.
pub trait Session {
    /// Read the currently preferred link state.
    fn state(&self) -> LinkState;

    /// A bounded snapshot, in deterministic preference order (Wi-Fi before
    /// cellular). Fixed-route sessions return one entry.
    fn routes(&self) -> Routes {
        Routes([Some(self.state()), None])
    }

    /// Link readiness and permission are required for admission. This is not a
    /// reachability or peer-authentication check.
    fn admit(&self, policy: RoutePolicy) -> Option<AdmittedRoute> {
        self.routes().admit(policy)
    }
    /// Called on the owner that opened the session, on readiness or deadline.
    fn poll(&mut self, _now: Instant) -> Result<(), Error> {
        Ok(())
    }
    /// Return the next required service deadline, if one exists.
    fn next_service(&self) -> Option<Instant> {
        None
    }
    /// Consume a coalesced incoming-packet progress hint where supported.
    fn take_ingress(&self) -> bool {
        false
    }
    /// Request stop and retire the connection owner.
    fn stop(&mut self) -> Result<(), Error>;

    /// Poll until a configured route is ready, terminal, or the timeout expires using the
    /// caller's wait function.
    fn wait_ready(
        &mut self,
        timeout: Duration,
        mut wait: impl FnMut(Duration),
    ) -> Result<(), Error> {
        let until = Instant::now()
            .checked_add(timeout)
            .ok_or(Error::timeout())?;
        loop {
            let progress = self.poll(Instant::now());
            let routes = self.routes();
            if routes.states().any(LinkState::ready) {
                return Ok(());
            }
            if !routes
                .states()
                .any(|state| matches!(state.status, Status::Connecting | Status::Retrying(_)))
            {
                progress?;
                return Err(routes
                    .states()
                    .find_map(|state| match state.status {
                        Status::Failed(error) => Some(error),
                        _ => None,
                    })
                    .unwrap_or(Error::closed()));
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
// Dispatch owns only requested routes, with no box or additional execution owner.
enum Ip<W, C> {
    External(External),
    Wifi(W),
    Cellular(C),
    Both(W, C),
}
impl<W: Session, C: Session> Session for Ip<W, C> {
    fn state(&self) -> LinkState {
        match self {
            Self::External(link) => link.state(),
            Self::Wifi(link) => link.state(),
            Self::Cellular(link) => link.state(),
            Self::Both(wifi, cellular) => {
                let first = wifi.state();
                if first.bindable() {
                    first
                } else {
                    cellular.state()
                }
            }
        }
    }
    fn routes(&self) -> Routes {
        Routes(match self {
            Self::Both(wifi, cellular) => [Some(wifi.state()), Some(cellular.state())],
            _ => [Some(self.state()), None],
        })
    }
    fn poll(&mut self, now: Instant) -> Result<(), Error> {
        match self {
            Self::External(link) => link.poll(now),
            Self::Wifi(link) => link.poll(now),
            Self::Cellular(link) => link.poll(now),
            Self::Both(wifi, cellular) => wifi.poll(now).and(cellular.poll(now)),
        }
    }
    fn next_service(&self) -> Option<Instant> {
        match self {
            Self::External(link) => link.next_service(),
            Self::Wifi(link) => link.next_service(),
            Self::Cellular(link) => link.next_service(),
            Self::Both(wifi, cellular) => wifi
                .next_service()
                .into_iter()
                .chain(cellular.next_service())
                .min(),
        }
    }
    fn take_ingress(&self) -> bool {
        match self {
            Self::External(link) => link.take_ingress(),
            Self::Wifi(link) => link.take_ingress(),
            Self::Cellular(link) => link.take_ingress(),
            Self::Both(wifi, cellular) => wifi.take_ingress() | cellular.take_ingress(),
        }
    }
    fn stop(&mut self) -> Result<(), Error> {
        match self {
            Self::External(link) => link.stop(),
            Self::Wifi(link) => link.stop(),
            Self::Cellular(link) => link.stop(),
            Self::Both(wifi, cellular) => wifi.stop().and(cellular.stop()),
        }
    }
}

struct External(bool, NonZeroU32);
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
            session: self.1,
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
    _: WifiAuth<'_>,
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

/// Open the requested route with a nonblocking task-context wake callback.
/// Managed connections require a configured provider. System and offline
/// sessions require no wake callback.
///
/// # Examples
///
/// Use the operating system's existing network configuration:
///
/// ```
/// use connectivity::{Config, Route, RoutePolicy, Session};
///
/// let mut link = connectivity::open(Config::System, || {}).unwrap();
/// let route = link.admit(RoutePolicy::WifiOrSystem).unwrap();
/// assert_eq!(route.route(), Route::System);
/// link.stop().unwrap();
/// ```
///
/// Admission indicates link readiness and policy permission. The caller
/// still needs to establish a socket connection and authenticate its peer.
pub fn open(
    config: Config<'_>,
    wake: impl Fn() + Clone + Send + Sync + 'static,
) -> Result<impl Session, Error> {
    Ok(match config {
        Config::Offline => Ip::External(External(false, session_id()?)),
        Config::System => Ip::External(External(true, session_id()?)),
        Config::Wifi { ssid, auth } => Ip::Wifi(open_wifi(ssid, auth, wake)?),
        Config::Cellular { apn, ingress } => Ip::Cellular(open_cellular(apn, ingress, wake)?),
        Config::WifiCellular {
            ssid,
            auth,
            apn,
            ingress,
        } => {
            if !configured(Route::Wifi) {
                return Err(Error::unsupported(Route::Wifi));
            }
            if !configured(Route::Cellular) {
                return Err(Error::unsupported(Route::Cellular));
            }
            let mut wifi = open_wifi(ssid, auth, wake.clone())?;
            match open_cellular(apn, ingress, wake) {
                Ok(cellular) => Ip::Both(wifi, cellular),
                Err(error) => {
                    wifi.stop()?;
                    return Err(error);
                }
            }
        }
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
        assert_eq!(
            link.admit(RoutePolicy::AnyConfigured)
                .unwrap()
                .interface_index(),
            None
        );
        assert_eq!(link.next_service(), None);
        #[cfg(not(any(feature = "wifi", feature = "cellular")))]
        assert!(std::mem::size_of_val(&link) <= 8);
        link.stop().unwrap();
        assert!(!link.state().ready());
        assert_eq!(link.admit(RoutePolicy::AnyConfigured), None);
        assert!(!open(Config::Offline, || {}).ok().unwrap().state().ready());
    }

    #[test]
    fn addressed_managed_link_requires_interface_identity_for_egress() {
        let mut state = LinkState {
            route: Route::Wifi,
            interface_index: None,
            status: Status::Online { address: None },
            generation: 1,
            session: session_id().unwrap(),
        };
        assert!(state.ready());
        assert!(!state.bindable());
        state.interface_index = NonZeroU32::new(3);
        assert!(state.bindable());
    }

    struct TestLink {
        state: LinkState,
        stop_error: Option<Error>,
        polls: usize,
    }

    impl TestLink {
        fn online(route: Route, index: u32) -> Self {
            Self {
                state: LinkState {
                    route,
                    interface_index: NonZeroU32::new(index),
                    status: Status::Online { address: None },
                    generation: 0,
                    session: session_id().unwrap(),
                },
                stop_error: None,
                polls: 0,
            }
        }
    }

    impl Session for TestLink {
        fn state(&self) -> LinkState {
            self.state
        }
        fn poll(&mut self, _: Instant) -> Result<(), Error> {
            self.polls += 1;
            match self.state.status {
                Status::Failed(error) => Err(error),
                _ => Ok(()),
            }
        }
        fn stop(&mut self) -> Result<(), Error> {
            self.state.status = Status::Stopped;
            self.stop_error.map_or(Ok(()), Err)
        }
    }

    #[test]
    fn admitted_routes_fail_over_only_when_permitted_and_retire_on_replacement() {
        let wifi = TestLink::online(Route::Wifi, 2);
        let cell = TestLink::online(Route::Cellular, 3);
        let mut session = Ip::Both(wifi, cell);
        let first = session.admit(RoutePolicy::AnyConfigured).unwrap();
        assert_eq!(first.route(), Route::Wifi);
        assert_eq!(first.interface_index().unwrap().get(), 2);

        let Ip::Both(wifi, _) = &mut session else {
            unreachable!()
        };
        wifi.state.status = Status::Retrying(Error::unavailable());
        assert_eq!(session.admit(RoutePolicy::WifiOrSystem), None);
        let fallback = session.admit(RoutePolicy::AnyConfigured).unwrap();
        assert_eq!(fallback.route(), Route::Cellular);
        assert_eq!(fallback.interface_index().unwrap().get(), 3);

        let Ip::Both(wifi, _) = &mut session else {
            unreachable!()
        };
        wifi.state.status = Status::Online { address: None };
        wifi.state.generation += 1;
        let recovered = session.admit(RoutePolicy::AnyConfigured).unwrap();
        assert_eq!(recovered.route(), Route::Wifi);
        assert_ne!(recovered, first);
        assert_eq!(recovered.interface_index(), first.interface_index());

        // A fresh lifetime using the same interface and generation is distinct.
        let Ip::Both(wifi, _) = &mut session else {
            unreachable!()
        };
        *wifi = TestLink::online(Route::Wifi, 2);
        assert_ne!(session.admit(RoutePolicy::WifiOnly), Some(first));

        let Ip::Both(wifi, _) = &mut session else {
            unreachable!()
        };
        wifi.state.interface_index = None;
        assert_eq!(session.admit(RoutePolicy::WifiOnly), None);
        assert_eq!(session.admit(RoutePolicy::AnyConfigured), Some(fallback));

        assert_eq!(
            open(Config::System, || {})
                .unwrap()
                .admit(RoutePolicy::WifiOnly),
            None
        );
    }

    #[test]
    fn failure_on_one_bearer_does_not_skip_other_progress_or_retirement() {
        let mut wifi = TestLink::online(Route::Wifi, 2);
        wifi.state.status = Status::Failed(Error::unavailable());
        wifi.stop_error = Some(Error::timeout());
        let cell = TestLink::online(Route::Cellular, 3);
        let mut session = Ip::Both(wifi, cell);
        assert_eq!(session.poll(Instant::now()), Err(Error::unavailable()));
        session
            .wait_ready(Duration::ZERO, |_| panic!("cellular is already ready"))
            .unwrap();
        let Ip::Both(wifi, cell) = &session else {
            unreachable!()
        };
        assert_eq!((wifi.polls, cell.polls), (2, 2));
        assert_eq!(
            session.admit(RoutePolicy::AnyConfigured).unwrap().route(),
            Route::Cellular
        );
        assert_eq!(session.stop(), Err(Error::timeout()));
        assert!(session
            .routes()
            .states()
            .all(|link| link.status == Status::Stopped));
        assert_eq!(session.admit(RoutePolicy::AnyConfigured), None);
    }

    #[test]
    fn disabled_adapters_fail_explicitly() {
        #[cfg(not(feature = "wifi"))]
        assert_eq!(
            open(
                Config::Wifi {
                    ssid: b"network",
                    auth: WifiAuth::Open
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
