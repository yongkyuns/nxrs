//! Share one pinned relay connection between GNSS assistance and map tiles.
mod exchange;

use exchange::Exchange;
use maps::wire::{Key, Receiver, Response};

use super::{
    aiding::{ARTIFACT_EXCHANGE_LIMIT, EXCHANGE_LIMIT},
    Endpoint, Names,
};
use navigation::aiding::{ArtifactRequest, DownloadedAssistance};
use std::{
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub const DIRECT_RELAY_AVAILABLE: bool = !cellular::LINK_AVAILABLE;

const BLE_DEADLINE: Duration = Duration::from_secs(25);
const RETRY: Duration = Duration::from_secs(30);
const REQUEST_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Default)]
pub struct Relays {
    pub map: Option<Endpoint>,
    pub time: Option<Endpoint>,
    pub phone_time: bool,
}

impl Relays {
    fn endpoint(&self, query: Query) -> Option<&Endpoint> {
        match query {
            Query::Tile(_) => self.map.as_ref().filter(|_| DIRECT_RELAY_AVAILABLE),
            Query::Time | Query::Artifact(_) => self.time.as_ref().or(self.map.as_ref()),
        }
    }
}

pub struct Requests<'a> {
    product: &'static str,
    worker: &'static str,
    relays: Relays,
    dial: Option<Dial>,
    key: Option<Key>,
    active: Option<Transfer<'a>>,
    next: Instant,
    throttle: Instant,
    try_ip: bool,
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
    pub fn new(relays: Relays, now: Instant, names: Names) -> Self {
        Self {
            product: names.product,
            worker: names.relay_worker,
            relays,
            dial: None,
            key: None,
            active: None,
            next: now,
            throttle: now,
            try_ip: false,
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

    pub fn next_service(
        &self,
        poll: Instant,
        phone_live: bool,
        time_at: Option<Instant>,
    ) -> Option<Instant> {
        if self.dial.is_some() {
            return Some(poll);
        }
        match self.active.as_ref() {
            Some(Transfer::Phone(deadline)) => Some(*deadline),
            Some(Transfer::Relay(deadline, _, _)) => Some(poll.min(*deadline)),
            None => {
                let direct = DIRECT_RELAY_AVAILABLE && self.relays.map.is_some();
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
        identity: impl FnOnce() -> io::Result<&'a tls::Identity>,
        phone_live: bool,
        phone: Option<Response>,
        time_at: Option<Instant>,
        now: Instant,
    ) -> Option<Reply> {
        self.service_phone(
            identity,
            phone_live,
            phone,
            time_at,
            now,
            None::<fn(Endpoint) -> io::Result<telemetry::radio::RelayStream>>,
        )
    }

    pub fn service_phone(
        &mut self,
        identity: impl FnOnce() -> io::Result<&'a tls::Identity>,
        phone_live: bool,
        phone: Option<Response>,
        time_at: Option<Instant>,
        now: Instant,
        open_phone: Option<impl FnOnce(Endpoint) -> io::Result<telemetry::radio::RelayStream>>,
    ) -> Option<Reply> {
        if time_at.is_none() {
            self.retire_aiding();
        }
        if !matches!(self.active, Some(Transfer::Relay(_, _, Relay::Dial))) {
            if let Some(dial) = &mut self.dial {
                if !matches!(dial.poll(), Ok(None)) {
                    self.dial = None;
                }
            }
        }
        let result = match self.active.as_mut() {
            Some(Transfer::Phone(deadline)) => match phone {
                Some(Response::Tile(tile)) if Some(tile.key) == self.key => {
                    self.active = None;
                    self.throttle = now;
                    return Some(Reply::Tile(Response::Tile(tile)));
                }
                Some(Response::Unavailable(failed)) if Some(failed) == self.key => {
                    Err(io::ErrorKind::NotFound.into())
                }
                _ if !phone_live || now >= *deadline => Err(io::ErrorKind::TimedOut.into()),
                _ => return None,
            },
            Some(Transfer::Relay(deadline, query, relay))
                if (query.is_aiding() || DIRECT_RELAY_AVAILABLE) && now < *deadline =>
            {
                let result = relay.poll(*query, &self.relays, &mut self.dial, identity);
                if query.is_aiding() && Instant::now() >= *deadline {
                    Err(io::ErrorKind::TimedOut.into())
                } else {
                    result
                }
            }
            Some(Transfer::Relay(..)) => Err(io::ErrorKind::TimedOut.into()),
            None => {
                if time_at.is_some_and(|at| now >= at) {
                    let query = self.artifact.map_or(Query::Time, Query::Artifact);
                    if let Some(endpoint) =
                        self.relays.endpoint(query).copied().filter(|_| self.dial.is_none())
                    {
                        let started = if self.relays.phone_time {
                            let open = open_phone?;
                            open(endpoint).and_then(|stream| {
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
                            self.start_relay(endpoint, query, now)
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
                if phone_live && !self.try_ip {
                    self.throttle = now + REQUEST_INTERVAL;
                    self.active = Some(Transfer::Phone(now + BLE_DEADLINE));
                } else if let Some(endpoint) = self
                    .relays
                    .endpoint(Query::Tile(key))
                    .filter(|_| self.dial.is_none())
                {
                    if self.start_relay(*endpoint, Query::Tile(key), now).is_ok() {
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
                    && DIRECT_RELAY_AVAILABLE
                    && self.relays.map.is_some();
                self.active = None;
                self.next = if self.try_ip { now } else { now + RETRY };
                None
            }
        }
    }

    fn start_relay(&mut self, endpoint: Endpoint, query: Query, now: Instant) -> io::Result<()> {
        self.dial = Some(Dial::start(endpoint, self.worker)?);
        self.active = Some(Transfer::Relay(now + query.limit(), query, Relay::Dial));
        Ok(())
    }
}

// A kernel TCP connect may wait for SYN retransmission. Keep it off the BLE,
// collector and display loops. During normal operation joins occur after the
// attempt finishes, including when the viewport has changed.
struct Dial(Option<JoinHandle<io::Result<TcpStream>>>);

impl Dial {
    fn start(endpoint: Endpoint, worker: &'static str) -> io::Result<Self> {
        if !tls::Identity::SUPPORTS_PINNED_CLIENT {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "relay TLS is unavailable",
            ));
        }
        thread::Builder::new()
            .name(worker.into())
            .stack_size(8 * 1024)
            .spawn(move || {
                TcpStream::connect_timeout(
                    &SocketAddr::V4(endpoint.address),
                    Duration::from_secs(3),
                )
            })
            .map(|thread| Self(Some(thread)))
    }

    fn poll(&mut self) -> io::Result<Option<TcpStream>> {
        if self.0.as_ref().is_some_and(|task| task.is_finished()) {
            self.0
                .take()
                .unwrap()
                .join()
                .map_err(|_| io::Error::other("relay dial panicked"))?
                .map(Some)
        } else {
            Ok(None)
        }
    }
}

impl Drop for Dial {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            let _ = task.join();
        }
    }
}

enum Relay<'a> {
    Dial,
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
    Phone(telemetry::radio::RelayStream),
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
    ) -> io::Result<Self> {
        let exchange = Exchange::new(query)?;
        let connection = identity
            .connect_pinned(stream, endpoint.pin, query.limit())
            .map_err(|_| io::ErrorKind::PermissionDenied)?;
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
        dial: &mut Option<Dial>,
        identity: impl FnOnce() -> io::Result<&'a tls::Identity>,
    ) -> io::Result<Option<Reply>> {
        match self {
            Self::Dial => {
                let result = dial.as_mut().unwrap().poll();
                if !matches!(&result, Ok(None)) {
                    *dial = None;
                }
                if let Some(socket) = result? {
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
                    *ready = connection
                        .poll()
                        .map_err(|_| io::ErrorKind::PermissionDenied)?;
                    if !*ready {
                        return Ok(None);
                    }
                }
                return exchange.poll(connection, gnss::monotonic_us);
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use maps::Zoom;

    fn endpoint() -> Endpoint {
        Endpoint {
            address: std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 9),
            pin: [1; 32],
        }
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
    fn time_schedules_before_a_fix_without_a_map_or_phone() {
        let now = Instant::now();
        let mut requests = Requests::new(
            Relays {
                time: Some(endpoint()),
                ..Relays::default()
            },
            now,
            Names::default(),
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
        assert!(requests.dial.is_none());
        let no_relay = Requests::new(Relays::default(), now, Names::default());
        assert_eq!(no_relay.next_service(poll, false, Some(now)), None);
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
            DIRECT_RELAY_AVAILABLE.then_some(map.pin)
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
        let mut requests = Requests::new(relays, now, Names::default());
        requests.select(Some(key()), now);
        assert_eq!(
            requests.next_service(now, false, None),
            DIRECT_RELAY_AVAILABLE.then_some(now)
        );
    }

    #[test]
    fn time_start_is_reported_only_after_a_dial_is_admitted() {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let SocketAddr::V4(address) = listener.local_addr().unwrap() else {
            unreachable!()
        };
        let now = Instant::now();
        let mut requests = Requests::new(
            Relays {
                time: Some(Endpoint {
                    address,
                    ..endpoint()
                }),
                ..Relays::default()
            },
            now,
            Names::default(),
        );
        let result = requests.service(|| unreachable!(), false, None, Some(now), now);
        if tls::Identity::SUPPORTS_PINNED_CLIENT {
            assert!(matches!(result, Some(Reply::TimeStarted)));
            assert!(requests.dial.is_some());
            assert!(requests.retire_aiding());
            assert!(!requests.retire_aiding());
        } else {
            assert!(matches!(result, Some(Reply::AidingUnavailable)));
            assert!(requests.dial.is_none());
            assert!(!requests.retire_aiding());
        }
    }

    #[test]
    fn failed_dial_releases_its_slot_and_schedules_retry_without_external_work() {
        for query in [Query::Tile(key()), Query::Time, Query::Artifact(artifact())] {
            if matches!(query, Query::Tile(_)) && !DIRECT_RELAY_AVAILABLE {
                continue;
            }
            let task = thread::spawn(|| Err(io::ErrorKind::ConnectionRefused.into()));
            let deadline = Instant::now() + Duration::from_secs(1);
            while !task.is_finished() {
                assert!(Instant::now() < deadline);
                thread::yield_now();
            }
            let now = Instant::now();
            let mut requests = Requests::new(relays(), now, Names::default());
            if let Query::Tile(key) = query {
                requests.select(Some(key), now);
            }
            requests.dial = Some(Dial(Some(task)));
            requests.active = Some(Transfer::Relay(now + EXCHANGE_LIMIT, query, Relay::Dial));
            let result = requests.service(|| unreachable!(), false, None, Some(now), now);
            let retry_time = match query {
                Query::Tile(_) => {
                    assert!(result.is_none());
                    None
                }
                Query::Time | Query::Artifact(_) => {
                    assert!(matches!(
                        result,
                        Some(Reply::AidingUnavailable)
                    ));
                    Some(now + RETRY)
                }
            };
            assert!(requests.dial.is_none());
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
        let mut requests = Requests::new(relays(), now, Names::default());
        requests.active = Some(Transfer::Relay(deadline, Query::Time, Relay::Dial));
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
    fn artifact_uses_its_own_deadline_and_route_loss_retires_it_without_losing_the_dial() {
        let now = Instant::now();
        let mut requests = Requests::new(relays(), now, Names::default());
        requests.artifact(Some(artifact()));
        requests.active = Some(Transfer::Relay(
            now + ARTIFACT_EXCHANGE_LIMIT,
            Query::Artifact(artifact()),
            Relay::Dial,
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
            Relay::Dial,
        ));
        assert!(matches!(
            requests.service(|| unreachable!(), false, None, Some(now), now),
            Some(Reply::AidingUnavailable)
        ));
    }

    #[test]
    fn retired_time_source_releases_the_slot_without_publishing_a_time_reply() {
        let now = Instant::now();
        let mut requests = Requests::new(relays(), now, Names::default());
        let (finish, wait) = std::sync::mpsc::channel();
        requests.dial = Some(Dial(Some(thread::spawn(move || {
            let _ = wait.recv_timeout(Duration::from_secs(2));
            Err(io::ErrorKind::ConnectionRefused.into())
        }))));
        requests.active = Some(Transfer::Relay(
            now + EXCHANGE_LIMIT,
            Query::Time,
            Relay::Dial,
        ));
        requests.select(Some(key()), now);
        // Receiver UTC has retired the source. Its still-running connect is
        // reaped later, while phone map work can already use the transfer slot.
        assert!(requests
            .service(|| unreachable!(), true, None, None, now)
            .is_none());
        assert!(requests.dial.is_some());
        assert_eq!(requests.phone_request(), Some(key()));
        assert!(!requests.retire_aiding());
        assert_eq!(requests.phone_request(), Some(key()));
        let reply = tile_reply(key());
        assert!(
            matches!(requests.service(|| unreachable!(), true, Some(reply), None, now), Some(Reply::Tile(Response::Tile(tile))) if tile.key == key())
        );
        finish.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        while !requests
            .dial
            .as_ref()
            .unwrap()
            .0
            .as_ref()
            .unwrap()
            .is_finished()
        {
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
        assert!(requests
            .service(|| unreachable!(), false, None, None, now)
            .is_none());
        assert!(requests.dial.is_none());
    }

    #[test]
    fn route_retirement_only_clears_time_and_keeps_an_unfinished_dial_for_reaping() {
        let now = Instant::now();
        let mut requests = Requests::new(relays(), now, Names::default());
        requests.active = Some(Transfer::Relay(
            now + EXCHANGE_LIMIT,
            Query::Tile(key()),
            Relay::Dial,
        ));
        assert!(!requests.retire_aiding());
        assert!(matches!(
            requests.active,
            Some(Transfer::Relay(_, Query::Tile(_), _))
        ));
        let (finish, wait) = std::sync::mpsc::channel();
        requests.dial = Some(Dial(Some(thread::spawn(move || {
            let _ = wait.recv_timeout(Duration::from_secs(2));
            Err(io::ErrorKind::ConnectionRefused.into())
        }))));
        requests.active = Some(Transfer::Relay(
            now + EXCHANGE_LIMIT,
            Query::Time,
            Relay::Dial,
        ));
        assert!(requests.retire_aiding());
        assert!(requests.active.is_none());
        assert!(requests.dial.is_some());
        assert!(!requests.retire_aiding());
        let poll = now + Duration::from_millis(15);
        assert_eq!(requests.next_service(poll, false, None), Some(poll));
        finish.send(()).unwrap();
    }
}
