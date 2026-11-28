//! Share one pinned relay connection between time initialization and map tiles.
mod exchange;
mod tiles;

use exchange::Exchange;
pub use tiles::{Key, Receiver, Response, Tile, Zoom, SIDE};

use super::{aiding::EXCHANGE_LIMIT, Endpoint};
use navigation::aiding::TimeSample;
use std::{
    io,
    net::{SocketAddr, TcpStream},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub const DIRECT_RELAY_AVAILABLE: bool = !cellular::LINK_AVAILABLE;

const BLE_DEADLINE: Duration = Duration::from_secs(25);
const RETRY: Duration = Duration::from_secs(30);
const REQUEST_INTERVAL: Duration = Duration::from_secs(5);

pub struct Requests<'a> {
    relay: Option<Endpoint>,
    dial: Option<Dial>,
    key: Option<Key>,
    active: Option<Transfer<'a>>,
    next: Instant,
    throttle: Instant,
    try_ip: bool,
}

enum Transfer<'a> {
    Phone(Instant),
    Relay(Instant, Query, Relay<'a>),
}

#[derive(Clone, Copy)]
enum Query {
    Tile(Key),
    Time,
}

pub(super) struct ReceivedTime {
    pub sample: TimeSample,
    pub started_us: u64,
    pub received_us: u64,
}

pub(super) enum Reply {
    Tile(Response),
    Time(Option<ReceivedTime>),
}

impl<'a> Requests<'a> {
    pub fn new(relay: Option<Endpoint>, now: Instant) -> Self {
        Self {
            relay,
            dial: None,
            key: None,
            active: None,
            next: now,
            throttle: now,
            try_ip: false,
        }
    }

    pub fn select(&mut self, key: Option<Key>, now: Instant) {
        if key != self.key {
            self.key = key;
            if !matches!(self.active, Some(Transfer::Relay(_, Query::Time, _))) {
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
                let direct = DIRECT_RELAY_AVAILABLE && self.relay.is_some();
                let tile = (self.key.is_some() && ((phone_live && !self.try_ip) || direct))
                    .then_some(self.next.max(self.throttle));
                tile.into_iter().chain(time_at.filter(|_| direct)).min()
            }
        }
    }

    pub fn service(
        &mut self,
        identity: impl FnOnce() -> io::Result<&'a tls::Identity>,
        phone_live: bool,
        phone: Option<Response>,
        time_at: Option<Instant>,
        now: Instant,
    ) -> Option<Reply> {
        if time_at.is_none() && matches!(self.active, Some(Transfer::Relay(_, Query::Time, _))) {
            self.active = None;
        }
        if DIRECT_RELAY_AVAILABLE
            && !matches!(self.active, Some(Transfer::Relay(_, _, Relay::Dial)))
        {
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
                if DIRECT_RELAY_AVAILABLE && now < *deadline =>
            {
                let result = relay.poll(*query, self.relay.unwrap(), &mut self.dial, identity);
                if matches!(query, Query::Time) && Instant::now() >= *deadline {
                    Err(io::ErrorKind::TimedOut.into())
                } else {
                    result
                }
            }
            Some(Transfer::Relay(..)) => Err(io::ErrorKind::TimedOut.into()),
            None => {
                if time_at.is_some_and(|at| now >= at) {
                    if let Some(endpoint) = self
                        .relay
                        .filter(|_| DIRECT_RELAY_AVAILABLE && self.dial.is_none())
                    {
                        return match self.start_relay(endpoint, Query::Time, now) {
                            Ok(()) => None,
                            Err(_) => Some(Reply::Time(None)),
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
                    .relay
                    .filter(|_| DIRECT_RELAY_AVAILABLE && self.dial.is_none())
                {
                    if self.start_relay(endpoint, Query::Tile(key), now).is_ok() {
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
                log::warn!("motion-tracker relay: {error}");
            }
        }
        match result {
            Ok(None) => None,
            Ok(Some(reply @ Reply::Time(_))) => {
                self.active = None;
                Some(reply)
            }
            Err(_) if matches!(self.active, Some(Transfer::Relay(_, Query::Time, _))) => {
                self.active = None;
                Some(Reply::Time(None))
            }
            Ok(Some(reply @ Reply::Tile(Response::Tile(_)))) => {
                self.active = None;
                self.throttle = now;
                Some(reply)
            }
            Ok(Some(Reply::Tile(Response::Unavailable(_)))) | Err(_) => {
                self.try_ip =
                    matches!(self.active, Some(Transfer::Phone(_))) && self.relay.is_some();
                self.active = None;
                self.next = if self.try_ip { now } else { now + RETRY };
                None
            }
        }
    }

    fn start_relay(&mut self, endpoint: Endpoint, query: Query, now: Instant) -> io::Result<()> {
        self.dial = Some(Dial::start(endpoint)?);
        self.active = Some(Transfer::Relay(now + EXCHANGE_LIMIT, query, Relay::Dial));
        Ok(())
    }
}

// A kernel TCP connect may wait for SYN retransmission. Keep it off the BLE,
// collector and display loops. During normal operation joins occur after the
// attempt finishes, including when the viewport has changed.
struct Dial(Option<JoinHandle<io::Result<TcpStream>>>);

impl Dial {
    fn start(endpoint: Endpoint) -> io::Result<Self> {
        if !tls::Identity::SUPPORTS_PINNED_CLIENT {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "relay TLS is unavailable",
            ));
        }
        thread::Builder::new()
            .name("tracker-relay-dial".into())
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
        connection: tls::Connection<'a>,
        exchange: Exchange,
        ready: bool,
    },
}

impl<'a> Relay<'a> {
    fn poll(
        &mut self,
        query: Query,
        endpoint: Endpoint,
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
                    let connection = identity()?
                        .connect_pinned(socket, endpoint.pin, EXCHANGE_LIMIT)
                        .map_err(|_| io::ErrorKind::PermissionDenied)?;
                    *self = Self::Request {
                        connection,
                        exchange: Exchange::new(query),
                        ready: false,
                    };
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

    fn endpoint() -> Endpoint {
        Endpoint {
            address: std::net::SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 9),
            pin: [1; 32],
        }
    }

    fn key() -> Key {
        Key {
            zoom: Zoom::default(),
            x: 1,
            y: 1,
        }
    }

    #[test]
    fn time_schedules_before_a_fix_without_a_map_or_phone() {
        let now = Instant::now();
        let requests = Requests::new(Some(endpoint()), now);
        let poll = now + Duration::from_millis(15);
        assert_eq!(requests.next_service(poll, false, None), None);
        assert_eq!(
            requests.next_service(poll, false, Some(now)),
            DIRECT_RELAY_AVAILABLE.then_some(now)
        );
        let no_relay = Requests::new(None, now);
        assert_eq!(no_relay.next_service(poll, false, Some(now)), None);
    }

    #[test]
    fn failed_dial_releases_its_slot_and_schedules_retry_without_external_work() {
        if !DIRECT_RELAY_AVAILABLE {
            return;
        }
        for query in [Query::Tile(key()), Query::Time] {
            let task = thread::spawn(|| Err(io::ErrorKind::ConnectionRefused.into()));
            let deadline = Instant::now() + Duration::from_secs(1);
            while !task.is_finished() {
                assert!(Instant::now() < deadline);
                thread::yield_now();
            }
            let now = Instant::now();
            let mut requests = Requests::new(Some(endpoint()), now);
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
                Query::Time => {
                    assert!(matches!(result, Some(Reply::Time(None))));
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
        let mut requests = Requests::new(Some(endpoint()), now);
        requests.active = Some(Transfer::Relay(deadline, Query::Time, Relay::Dial));
        requests.select(Some(key()), now);
        assert!(
            matches!(requests.active, Some(Transfer::Relay(at, Query::Time, _)) if at == deadline)
        );
        assert!(matches!(
            requests.service(|| unreachable!(), true, None, Some(now), deadline),
            Some(Reply::Time(None))
        ));
        let retry = Some(deadline + RETRY);
        assert!(requests
            .service(|| unreachable!(), true, None, retry, deadline)
            .is_none());
        assert_eq!(requests.phone_request(), Some(key()));
        let reply = Response::Tile(Tile::blank_for_test(key()));
        assert!(
            matches!(requests.service(|| unreachable!(), true, Some(reply), retry, deadline), Some(Reply::Tile(Response::Tile(tile))) if tile.key == key())
        );
    }

    #[test]
    fn retired_time_source_releases_the_slot_without_publishing_a_time_reply() {
        let now = Instant::now();
        let mut requests = Requests::new(Some(endpoint()), now);
        let (finish, wait) = std::sync::mpsc::channel();
        requests.dial = Some(Dial(Some(thread::spawn(move || {
            let _ = wait.recv();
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
        let reply = Response::Tile(Tile::blank_for_test(key()));
        assert!(
            matches!(requests.service(|| unreachable!(), true, Some(reply), None, now), Some(Reply::Tile(Response::Tile(tile))) if tile.key == key())
        );
        finish.send(()).unwrap();
    }
}
