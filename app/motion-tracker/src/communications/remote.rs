//! Share one pinned relay connection between GNSS assistance and map tiles.
mod exchange;

use exchange::Exchange;
use logging::log;
use maps::wire::{Key, Receiver, Response};

use super::{
    aiding::{
        source::{ArtifactRequest, DownloadedAssistance},
        ARTIFACT_EXCHANGE_LIMIT, EXCHANGE_LIMIT,
    },
    Endpoint, Error,
};
use std::{
    io::{self, Read, Write},
    net::TcpStream,
    num::NonZeroU32,
    time::{Duration, Instant},
};

const BLE_DEADLINE: Duration = Duration::from_secs(25);
const RETRY: Duration = Duration::from_secs(30);
const REQUEST_INTERVAL: Duration = Duration::from_secs(5);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Default)]
pub struct Relays {
    pub map: Option<Endpoint>,
    pub time: Option<Endpoint>,
    pub phone_time: bool,
}

impl Relays {
    fn endpoint(&self, query: Query) -> Option<&Endpoint> {
        match query {
            Query::Tile(_) => self.map.as_ref(),
            Query::Time | Query::Artifact(_) => self.time.as_ref().or(self.map.as_ref()),
        }
    }
}

pub struct Requests<'a> {
    product: &'static str,
    relays: Relays,
    key: Option<Key>,
    active: Option<Transfer<'a>>,
    next: Instant,
    throttle: Instant,
    try_ip: bool,
    map_route: Option<connectivity::AdmittedRoute>,
    aiding_route: Option<connectivity::AdmittedRoute>,
    phone_peer: Option<NonZeroU32>,
    artifact: Option<ArtifactRequest>,
}

enum Transfer<'a> {
    Phone(Instant),
    Relay(Instant, Query, Relay<'a>),
}

#[derive(Clone, Copy)]
enum Query {
    Tile(Key),
    Time,
    Artifact(ArtifactRequest),
}

impl Query {
    fn is_aiding(self) -> bool {
        matches!(self, Self::Time | Self::Artifact(_))
    }

    fn limit(self) -> Duration {
        match self {
            Self::Artifact(_) => ARTIFACT_EXCHANGE_LIMIT,
            _ => EXCHANGE_LIMIT,
        }
    }
}

pub(super) enum Reply {
    Tile(Response),
    TimeStarted,
    Aiding(DownloadedAssistance),
    AidingUnavailable,
}

impl<'a> Requests<'a> {
    pub fn new(relays: Relays, now: Instant, product: &'static str) -> Self {
        Self {
            product,
            relays,
            key: None,
            active: None,
            next: now,
            throttle: now,
            try_ip: false,
            map_route: None,
            aiding_route: None,
            phone_peer: None,
            artifact: None,
        }
    }

    /// Choose the next assistance query; a cached artifact only needs fresh time.
    pub fn artifact(&mut self, request: Option<ArtifactRequest>) {
        self.artifact = request;
    }

    pub fn select(&mut self, key: Option<Key>, now: Instant) {
        if key != self.key {
            self.key = key;
            if !matches!(self.active, Some(Transfer::Relay(_, query, _)) if query.is_aiding()) {
                self.active = None;
            }
            self.try_ip = false;
            self.next = now;
        }
    }

    pub fn phone_request(&self) -> Option<Key> {
        if matches!(self.active, Some(Transfer::Phone(_))) {
            self.key
        } else {
            None
        }
    }

    pub fn retire_aiding(&mut self) -> bool {
        if matches!(self.active, Some(Transfer::Relay(_, query, _)) if query.is_aiding()) {
            self.active = None;
            true
        } else {
            false
        }
    }

    /// Independently retire work on a replaced route. Phone relays have a
    /// different admission lifetime and survive unrelated IP transitions.
    pub fn set_routes(
        &mut self,
        map: Option<connectivity::AdmittedRoute>,
        aiding: Option<connectivity::AdmittedRoute>,
    ) -> bool {
        if map != self.map_route {
            self.try_ip = false;
            if matches!(self.active, Some(Transfer::Relay(_, Query::Tile(_), _))) {
                self.active = None;
            }
            self.map_route = map;
        }
        let retired =
            !self.relays.phone_time && aiding != self.aiding_route && self.retire_aiding();
        self.aiding_route = aiding;
        retired
    }

    pub fn next_service(
        &self,
        poll: Instant,
        phone_live: bool,
        time_at: Option<Instant>,
    ) -> Option<Instant> {
        match self.active.as_ref() {
            Some(Transfer::Phone(deadline)) => Some(*deadline),
            Some(Transfer::Relay(deadline, _, _)) => Some(poll.min(*deadline)),
            None => {
                let direct = self.map_route.is_some() && self.relays.map.is_some();
                let tile = (self.key.is_some() && ((phone_live && !self.try_ip) || direct))
                    .then_some(self.next.max(self.throttle));
                tile.into_iter()
                    .chain(time_at.filter(|_| self.relays.endpoint(Query::Time).is_some()))
                    .min()
            }
        }
    }

    #[cfg(test)]
    pub fn service(
        &mut self,
        identity: impl FnOnce() -> Result<&'a tls::Identity, tls::Error>,
        phone_live: bool,
        phone: Option<Response>,
        time_at: Option<Instant>,
        now: Instant,
    ) -> Option<Reply> {
        self.service_phone(
            identity,
            phone_live.then_some(NonZeroU32::MIN),
            phone,
            time_at,
            now,
            None::<fn(Endpoint) -> io::Result<connectivity::ble::relay::RelayStream>>,
        )
    }

    pub fn service_phone(
        &mut self,
        identity: impl FnOnce() -> Result<&'a tls::Identity, tls::Error>,
        phone_peer: Option<NonZeroU32>,
        phone: Option<Response>,
        time_at: Option<Instant>,
        now: Instant,
        open_phone: Option<
            impl FnOnce(Endpoint) -> io::Result<connectivity::ble::relay::RelayStream>,
        >,
    ) -> Option<Reply> {
        let same_phone = self.phone_peer == phone_peer;
        self.phone_peer = phone_peer;
        if time_at.is_none() {
            self.retire_aiding();
        }
        let result = match self.active.as_mut() {
            // Check the admitted peer and deadline before considering a reply,
            // even if a replacement connection supplied a matching tile key.
            Some(Transfer::Phone(deadline))
                if !same_phone || phone_peer.is_none() || now >= *deadline =>
            {
                Err(io::ErrorKind::TimedOut.into())
            }
            Some(Transfer::Phone(_)) => match phone {
                Some(Response::Tile(tile)) if Some(tile.key) == self.key => {
                    self.active = None;
                    self.throttle = now;
                    return Some(Reply::Tile(Response::Tile(tile)));
                }
                Some(Response::Unavailable(failed)) if Some(failed) == self.key => {
                    Err(io::ErrorKind::NotFound.into())
                }
                _ => return None,
            },
            Some(Transfer::Relay(_, query, _))
                if query.is_aiding()
                    && self.relays.phone_time
                    && (!same_phone || phone_peer.is_none()) =>
            {
                Err(io::ErrorKind::NotConnected.into())
            }
            Some(Transfer::Relay(deadline, query, relay))
                if (query.is_aiding() || self.map_route.is_some()) && now < *deadline =>
            {
                let route = if query.is_aiding() {
                    self.aiding_route
                } else {
                    self.map_route
                };
                let result = relay.poll(*query, &self.relays, route, now, identity);
                if Instant::now().max(now) >= *deadline {
                    Err(io::ErrorKind::TimedOut.into())
                } else {
                    result
                }
            }
            Some(Transfer::Relay(..)) => Err(io::ErrorKind::TimedOut.into()),
            None => {
                // A cancelled phone relay can still own its pipe until its close
                // frame drains. A map request can progress during that wait.
                if time_at.is_some_and(|at| now >= at)
                    && (!self.relays.phone_time || (phone_peer.is_some() && open_phone.is_some()))
                {
                    let query = self.artifact.map_or(Query::Time, Query::Artifact);
                    if let Some(endpoint) = self.relays.endpoint(query).copied() {
                        let started = if self.relays.phone_time {
                            let open = open_phone?;
                            open(endpoint).map_err(Error::Io).and_then(|stream| {
                                let relay = Relay::connected(
                                    identity()?,
                                    Transport::Phone(stream),
                                    endpoint,
                                    query,
                                )?;
                                self.active =
                                    Some(Transfer::Relay(now + query.limit(), query, relay));
                                Ok(())
                            })
                        } else {
                            self.start_relay(query, now)
                        };
                        return match started {
                            Ok(()) => Some(Reply::TimeStarted),
                            Err(_) => Some(Reply::AidingUnavailable),
                        };
                    }
                }
                let key = self.key?;
                if now < self.next || now < self.throttle {
                    return None;
                }
                if phone_peer.is_some() && !self.try_ip {
                    self.throttle = now + REQUEST_INTERVAL;
                    self.active = Some(Transfer::Phone(now + BLE_DEADLINE));
                } else if self.map_route.is_some()
                    && self.relays.endpoint(Query::Tile(key)).is_some()
                {
                    if self.start_relay(Query::Tile(key), now).is_ok() {
                        self.throttle = now + REQUEST_INTERVAL;
                    } else {
                        self.next = now + RETRY;
                    }
                }
                return None;
            }
        };
        if let Err(error) = &result {
            if matches!(self.active, Some(Transfer::Relay(..))) {
                log::warn!("{} relay: {error}", self.product);
            }
        }
        match result {
            Ok(None) => None,
            Ok(Some(
                reply @ (Reply::Aiding(_) | Reply::TimeStarted | Reply::AidingUnavailable),
            )) => {
                self.active = None;
                Some(reply)
            }
            Err(_) if matches!(self.active, Some(Transfer::Relay(_, query, _)) if query.is_aiding()) =>
            {
                self.active = None;
                Some(Reply::AidingUnavailable)
            }
            Ok(Some(reply @ Reply::Tile(Response::Tile(_)))) => {
                self.active = None;
                self.throttle = now;
                Some(reply)
            }
            Ok(Some(Reply::Tile(Response::Unavailable(_)))) | Err(_) => {
                self.try_ip = matches!(self.active, Some(Transfer::Phone(_)))
                    && self.map_route.is_some()
                    && self.relays.map.is_some();
                self.active = None;
                self.next = if self.try_ip { now } else { now + RETRY };
                None
            }
        }
    }

    fn start_relay(&mut self, query: Query, now: Instant) -> Result<(), Error> {
        if !tls::Identity::SUPPORTS_PINNED_CLIENT {
            return Err(Error::TlsUnavailable("relay"));
        }
        // Admit the attempt before any socket work so immediate failures still
        // spend the metered aiding allowance, just like asynchronous failures.
        self.active = Some(Transfer::Relay(now + query.limit(), query, Relay::Connect));
        Ok(())
    }
}

enum Relay<'a> {
    Connect,
    Dial(tls::TcpDial),
    Request {
        connection: tls::Connection<'a, Transport>,
        exchange: Exchange,
        ready: bool,
    },
}

// Erase the bearer before entering the TLS SDK. Both routes retain the same
// certificate pin, deadline and exchange state.
enum Transport {
    Socket(TcpStream),
    Phone(connectivity::ble::relay::RelayStream),
}

impl Read for Transport {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Socket(socket) => socket.read(bytes),
            Self::Phone(phone) => phone.read(bytes),
        }
    }
}

impl Write for Transport {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Socket(socket) => socket.write(bytes),
            Self::Phone(phone) => phone.write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Socket(socket) => socket.flush(),
            Self::Phone(phone) => phone.flush(),
        }
    }
}

impl tls::Stream for Transport {
    fn prepare(&mut self) -> io::Result<()> {
        match self {
            Self::Socket(socket) => socket.prepare(),
            Self::Phone(phone) => phone.prepare(),
        }
    }

    fn abort(&mut self) {
        match self {
            Self::Socket(socket) => socket.abort(),
            Self::Phone(phone) => phone.abort(),
        }
    }

    fn retire(self) {
        match self {
            Self::Socket(socket) => socket.retire(),
            Self::Phone(phone) => phone.retire(),
        }
    }
}

impl<'a> Relay<'a> {
    fn connected(
        identity: &'a tls::Identity,
        stream: Transport,
        endpoint: Endpoint,
        query: Query,
    ) -> Result<Self, Error> {
        let exchange = Exchange::new(query)?;
        let connection = identity.connect_pinned(stream, endpoint.pin, query.limit())?;
        Ok(Self::Request {
            connection,
            exchange,
            ready: false,
        })
    }

    fn poll(
        &mut self,
        query: Query,
        relays: &Relays,
        route: Option<connectivity::AdmittedRoute>,
        now: Instant,
        identity: impl FnOnce() -> Result<&'a tls::Identity, tls::Error>,
    ) -> Result<Option<Reply>, Error> {
        match self {
            Self::Connect => {
                let endpoint = relays.endpoint(query).unwrap();
                let route = route.ok_or(io::ErrorKind::NotConnected)?;
                *self = Self::Dial(tls::TcpDial::start_on(
                    endpoint.address,
                    route.interface_index(),
                    now + CONNECT_TIMEOUT,
                )?);
            }
            Self::Dial(dial) => {
                if let Some(socket) = dial.poll(now)? {
                    *self = Self::connected(
                        identity()?,
                        Transport::Socket(socket),
                        *relays.endpoint(query).unwrap(),
                        query,
                    )?;
                }
            }
            Self::Request {
                connection,
                exchange,
                ready,
            } => {
                if !*ready {
                    *ready = connection.poll()?;
                    if !*ready {
                        return Ok(None);
                    }
                }
                return exchange
                    .poll(connection, gnss::monotonic_us)
                    .map_err(Error::Io);
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use maps::Zoom;
    use std::net::SocketAddr;

    fn endpoint() -> Endpoint {
        Endpoint {
            address: std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 9),
            pin: [1; 32],
        }
    }

    fn system_requests<'a>(relays: Relays, now: Instant, product: &'static str) -> Requests<'a> {
        let mut requests = Requests::new(relays, now, product);
        let system = connectivity::open(connectivity::Config::System, || {}).unwrap();
        let route = connectivity::Session::admit(&system, connectivity::RoutePolicy::WifiOrSystem);
        requests.set_routes(route, route);
        requests
    }

    fn relays() -> Relays {
        Relays {
            map: Some(endpoint()),
            time: None,
            phone_time: false,
        }
    }

    fn key() -> Key {
        Key {
            zoom: Zoom::default(),
            x: 1,
            y: 1,
        }
    }

    fn tile_reply(key: Key) -> Response {
        let mut bytes = key.request().to_vec();
        bytes.push(0);
        bytes.extend([0; 32]);
        bytes.extend([85; maps::SIDE]);
        bytes.extend([0; 85 * maps::SIDE]);
        let mut input = bytes.as_slice();
        let mut receiver = Receiver::default();
        loop {
            if let Some(reply) = receiver.poll(&mut input, Some(key)).unwrap() {
                return reply;
            }
        }
    }

    fn artifact() -> ArtifactRequest {
        ArtifactRequest {
            format: gnss::aiding::FormatId(*b"TST2"),
            product: gnss::aiding::Product::Live,
            horizon_days: 0,
            max_bytes: 128,
        }
    }

    #[test]
    fn replacement_retires_only_the_affected_transfer() {
        let now = Instant::now();
        let mut requests = system_requests(Relays::default(), now, "telemetry");
        let old = requests.map_route;
        let replacement = connectivity::open(connectivity::Config::System, || {}).unwrap();
        let current =
            connectivity::Session::admit(&replacement, connectivity::RoutePolicy::AnyConfigured);
        assert_ne!(old, current);

        requests.active = Some(Transfer::Relay(
            now + CONNECT_TIMEOUT,
            Query::Tile(key()),
            Relay::Connect,
        ));
        assert!(!requests.set_routes(old, current));
        assert!(requests.active.is_some());
        assert!(!requests.set_routes(current, current));
        assert!(requests.active.is_none());

        requests.active = Some(Transfer::Relay(
            now + CONNECT_TIMEOUT,
            Query::Time,
            Relay::Connect,
        ));
        assert!(!requests.set_routes(old, current));
        assert!(requests.active.is_some());
        assert!(requests.set_routes(old, None));
        assert!(requests.active.is_none());

        requests.active = Some(Transfer::Phone(now + BLE_DEADLINE));
        assert!(!requests.set_routes(None, current));
        assert!(matches!(requests.active, Some(Transfer::Phone(_))));
    }

    #[test]
    fn phone_reply_requires_the_admitted_peer_and_unexpired_request() {
        let peer = Some(NonZeroU32::MIN);
        let replacement = NonZeroU32::new(2);
        for (current, elapsed) in [
            (None, Duration::ZERO),
            (replacement, Duration::ZERO),
            (peer, BLE_DEADLINE),
        ] {
            let now = Instant::now();
            let mut requests = system_requests(relays(), now, "telemetry");
            requests.select(Some(key()), now);
            assert!(requests
                .service(|| unreachable!(), true, None, None, now)
                .is_none());
            assert_eq!(requests.phone_request(), Some(key()));
            assert!(requests
                .service_phone(
                    || unreachable!(),
                    current,
                    Some(tile_reply(key())),
                    None,
                    now + elapsed,
                    None::<fn(Endpoint) -> io::Result<connectivity::ble::relay::RelayStream>>,
                )
                .is_none());
            assert!(requests.phone_request().is_none());
        }
    }

    #[test]
    fn phone_replacement_retires_inner_aiding_before_exchange_progress() {
        let now = Instant::now();
        let mut requests = system_requests(
            Relays {
                phone_time: true,
                ..relays()
            },
            now,
            "telemetry",
        );
        requests.phone_peer = Some(NonZeroU32::MIN);
        requests.active = Some(Transfer::Relay(
            now + EXCHANGE_LIMIT,
            Query::Time,
            Relay::Connect,
        ));
        assert!(matches!(
            requests.service_phone(
                || unreachable!(),
                NonZeroU32::new(2),
                None,
                Some(now),
                now,
                None::<fn(Endpoint) -> io::Result<connectivity::ble::relay::RelayStream>>,
            ),
            Some(Reply::AidingUnavailable)
        ));
        assert!(requests.active.is_none());
    }

    #[test]
    fn time_schedules_before_a_fix_without_a_map_or_phone() {
        let now = Instant::now();
        let mut requests = system_requests(
            Relays {
                time: Some(endpoint()),
                ..Relays::default()
            },
            now,
            "telemetry",
        );
        let poll = now + Duration::from_millis(15);
        assert_eq!(requests.next_service(poll, false, None), None);
        assert_eq!(requests.next_service(poll, false, Some(now)), Some(now));
        // A time-only endpoint cannot become a map fallback.
        requests.select(Some(key()), now);
        assert_eq!(requests.next_service(poll, false, None), None);
        assert!(requests
            .service(|| unreachable!(), false, None, None, now)
            .is_none());
        assert!(requests.active.is_none());
        let no_relay = system_requests(Relays::default(), now, "telemetry");
        assert_eq!(no_relay.next_service(poll, false, Some(now)), None);
    }

    #[test]
    fn due_phone_aiding_defers_to_a_tile_while_the_relay_slot_is_busy() {
        let now = Instant::now();
        let relay = endpoint();
        let pending_tile = || {
            let mut requests = system_requests(
                Relays {
                    time: Some(relay),
                    phone_time: true,
                    ..Relays::default()
                },
                now,
                "telemetry",
            );
            requests.select(Some(key()), now);
            requests
        };

        let mut requests = pending_tile();
        assert!(requests
            .service(|| unreachable!(), true, None, Some(now), now)
            .is_none());
        assert_eq!(requests.phone_request(), Some(key()));
        assert_eq!(
            requests.next_service(now, true, None),
            Some(now + BLE_DEADLINE)
        );

        // With a relay slot available, a due aiding query still goes first.
        let mut requests = pending_tile();
        let open = |endpoint: Endpoint| {
            assert_eq!(endpoint.address, relay.address);
            Err(io::ErrorKind::ConnectionRefused.into())
        };
        assert!(matches!(
            requests.service_phone(
                || unreachable!(),
                Some(NonZeroU32::MIN),
                None,
                Some(now),
                now,
                Some(open)
            ),
            Some(Reply::AidingUnavailable)
        ));
        assert!(requests.phone_request().is_none());
    }

    #[test]
    fn time_uses_its_own_pin_or_the_map_endpoint_without_relaxing_map_policy() {
        let map = endpoint();
        let time = Endpoint {
            pin: [2; 32],
            ..map
        };
        let relays = Relays {
            map: Some(map),
            time: Some(time),
            phone_time: false,
        };
        assert_eq!(relays.endpoint(Query::Time).unwrap().pin, time.pin);
        assert_eq!(
            relays.endpoint(Query::Artifact(artifact())).unwrap().pin,
            time.pin
        );
        assert_eq!(
            relays
                .endpoint(Query::Tile(key()))
                .map(|endpoint| endpoint.pin),
            Some(map.pin)
        );
        assert_eq!(
            Relays {
                time: None,
                ..relays
            }
            .endpoint(Query::Time)
            .unwrap()
            .pin,
            map.pin
        );
        let now = Instant::now();
        let mut requests = system_requests(relays, now, "telemetry");
        requests.select(Some(key()), now);
        assert_eq!(requests.next_service(now, false, None), Some(now));
    }

    #[test]
    fn direct_tile_work_waits_for_the_selected_ip_route() {
        let now = Instant::now();
        let mut requests = system_requests(relays(), now, "telemetry");
        requests.select(Some(key()), now);
        requests.set_routes(None, None);
        assert_eq!(requests.next_service(now, false, None), None);
        assert!(requests
            .service(|| unreachable!(), false, None, None, now)
            .is_none());
        let system = connectivity::open(connectivity::Config::System, || {}).unwrap();
        let route = connectivity::Session::admit(&system, connectivity::RoutePolicy::WifiOrSystem);
        requests.set_routes(route, route);
        assert_eq!(requests.next_service(now, false, None), Some(now));
    }

    #[test]
    fn time_start_is_reported_only_after_a_dial_is_admitted() {
        let listener = tls::Identity::SUPPORTS_PINNED_CLIENT
            .then(|| std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap());
        let address = listener
            .as_ref()
            .map_or(SocketAddr::V4(endpoint().address), |socket| {
                socket.local_addr().unwrap()
            });
        let SocketAddr::V4(address) = address else {
            unreachable!()
        };
        let now = Instant::now();
        let mut requests = system_requests(
            Relays {
                time: Some(Endpoint {
                    address,
                    ..endpoint()
                }),
                ..Relays::default()
            },
            now,
            "telemetry",
        );
        let result = requests.service(|| unreachable!(), false, None, Some(now), now);
        if tls::Identity::SUPPORTS_PINNED_CLIENT {
            assert!(matches!(result, Some(Reply::TimeStarted)));
            assert!(requests
                .service(|| unreachable!(), false, None, Some(now), now)
                .is_none());
            assert!(matches!(
                requests.active,
                Some(Transfer::Relay(_, Query::Time, Relay::Dial(_)))
            ));
            assert!(requests.retire_aiding());
            assert!(!requests.retire_aiding());
        } else {
            assert!(matches!(result, Some(Reply::AidingUnavailable)));
            assert!(requests.active.is_none());
            assert!(!requests.retire_aiding());
        }
    }

    #[test]
    fn expired_relay_releases_its_slot_and_schedules_retry_without_external_work() {
        for query in [Query::Tile(key()), Query::Time, Query::Artifact(artifact())] {
            let now = Instant::now();
            let mut requests = system_requests(relays(), now, "telemetry");
            if let Query::Tile(key) = query {
                requests.select(Some(key), now);
            }
            requests.active = Some(Transfer::Relay(now, query, Relay::Connect));
            let result = requests.service(|| unreachable!(), false, None, Some(now), now);
            let retry_time = match query {
                Query::Tile(_) => {
                    assert!(result.is_none());
                    None
                }
                Query::Time | Query::Artifact(_) => {
                    assert!(matches!(result, Some(Reply::AidingUnavailable)));
                    Some(now + RETRY)
                }
            };
            assert!(requests.active.is_none());
            assert_eq!(
                requests.next_service(now, false, retry_time),
                Some(now + RETRY)
            );
        }
    }

    #[test]
    fn viewport_changes_preserve_time_query_and_timeout_does_not_delay_phone_maps() {
        let now = Instant::now();
        let deadline = now + EXCHANGE_LIMIT;
        let mut requests = system_requests(relays(), now, "telemetry");
        requests.active = Some(Transfer::Relay(deadline, Query::Time, Relay::Connect));
        requests.select(Some(key()), now);
        assert!(
            matches!(requests.active, Some(Transfer::Relay(at, Query::Time, _)) if at == deadline)
        );
        assert!(matches!(
            requests.service(|| unreachable!(), true, None, Some(now), deadline),
            Some(Reply::AidingUnavailable)
        ));
        let retry = Some(deadline + RETRY);
        assert!(requests
            .service(|| unreachable!(), true, None, retry, deadline)
            .is_none());
        assert_eq!(requests.phone_request(), Some(key()));
        let reply = tile_reply(key());
        assert!(
            matches!(requests.service(|| unreachable!(), true, Some(reply), retry, deadline), Some(Reply::Tile(Response::Tile(tile))) if tile.key == key())
        );
    }

    #[test]
    fn artifact_uses_its_own_deadline_and_route_loss_retires_it() {
        let now = Instant::now();
        let mut requests = system_requests(relays(), now, "telemetry");
        requests.artifact(Some(artifact()));
        requests.active = Some(Transfer::Relay(
            now + ARTIFACT_EXCHANGE_LIMIT,
            Query::Artifact(artifact()),
            Relay::Connect,
        ));
        requests.select(Some(key()), now);
        assert!(matches!(
            requests.active,
            Some(Transfer::Relay(_, Query::Artifact(_), _))
        ));
        assert_eq!(Query::Artifact(artifact()).limit(), ARTIFACT_EXCHANGE_LIMIT);
        assert_eq!(requests.next_service(now, false, Some(now)), Some(now));
        assert!(requests.retire_aiding());
        assert!(requests.active.is_none());
        requests.active = Some(Transfer::Relay(
            now,
            Query::Artifact(artifact()),
            Relay::Connect,
        ));
        assert!(matches!(
            requests.service(|| unreachable!(), false, None, Some(now), now),
            Some(Reply::AidingUnavailable)
        ));
    }

    #[test]
    fn retired_time_source_releases_the_slot_without_publishing_a_time_reply() {
        let now = Instant::now();
        let mut requests = system_requests(relays(), now, "telemetry");
        requests.active = Some(Transfer::Relay(
            now + EXCHANGE_LIMIT,
            Query::Time,
            Relay::Connect,
        ));
        requests.select(Some(key()), now);
        // Receiver UTC retires the source and releases the slot for phone maps.
        assert!(requests
            .service(|| unreachable!(), true, None, None, now)
            .is_none());
        assert_eq!(requests.phone_request(), Some(key()));
        assert!(!requests.retire_aiding());
        assert_eq!(requests.phone_request(), Some(key()));
        let reply = tile_reply(key());
        assert!(
            matches!(requests.service(|| unreachable!(), true, Some(reply), None, now), Some(Reply::Tile(Response::Tile(tile))) if tile.key == key())
        );
    }

    #[test]
    fn route_retirement_only_clears_aiding() {
        let now = Instant::now();
        let mut requests = system_requests(relays(), now, "telemetry");
        requests.active = Some(Transfer::Relay(
            now + EXCHANGE_LIMIT,
            Query::Tile(key()),
            Relay::Connect,
        ));
        assert!(!requests.retire_aiding());
        assert!(matches!(
            requests.active,
            Some(Transfer::Relay(_, Query::Tile(_), _))
        ));
        requests.active = Some(Transfer::Relay(
            now + EXCHANGE_LIMIT,
            Query::Time,
            Relay::Connect,
        ));
        assert!(requests.retire_aiding());
        assert!(requests.active.is_none());
        assert!(!requests.retire_aiding());
        let poll = now + Duration::from_millis(15);
        assert_eq!(requests.next_service(poll, false, None), None);
    }
}
