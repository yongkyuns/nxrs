//! Generic authenticated BLE byte-stream session. The application supplies
//! UUIDs and a TLS identity; the existing execution owner supplies wait turns.
use ble::peripheral;
use std::{
    io::{self, Read, Write},
    time::{Duration, Instant},
};

pub use ble::peripheral::{Link, Listener, Wake};
pub use ble::{peripheral::Service, Error as PeripheralError, Uuid};

/// Pairing requires both a BLE peripheral and an available TLS provider.
pub const AVAILABLE: bool = peripheral::AVAILABLE && tls::Identity::SUPPORTS_PAIRING;

/// Legacy polling and notification-capable BLE byte-stream UUID triples.
#[derive(Clone, Copy)]
pub struct BleServices {
    pub legacy: Service,
    pub notifications: Option<Service>,
}

/// BLE state only. It does not describe a collector, modem or map relay.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BleStatus {
    Idle,
    Pairing,
    Paired,
    Connected,
    Unavailable,
}

/// Pairing presentation state. The caller uses Idle before a session is opened
/// and Unavailable when opening fails or its owner stops.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct BleView {
    pub link: BleStatus,
    pub key: Option<[u8; 32]>,
}

impl Default for BleView {
    fn default() -> Self {
        Self {
            link: BleStatus::Idle,
            key: None,
        }
    }
}

/// Failure to open BLE or create its TLS pairing key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingError {
    Ble(ble::Error),
    Tls(tls::Error),
}

impl std::fmt::Display for PairingError {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ble(error) => write!(output, "BLE: {error:?}"),
            Self::Tls(error) => write!(output, "Pairing key: {error:?}"),
        }
    }
}

impl std::error::Error for PairingError {}

pub struct Bearer<T>(T);
impl<T: Link> Read for Bearer<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}
impl<T: Link> Write for Bearer<T> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
impl<T: Link> tls::Stream for Bearer<T> {
    fn input_is_empty(&self) -> bool {
        self.0.input_is_empty()
    }

    fn prepare(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn abort(&mut self) {
        self.0.abort();
    }
}

// A peer that never finishes authentication must not occupy the listener
// until the much longer, user-visible pairing lease expires.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

/// Retire the TLS stream before the listener that owns its native resources.
pub struct Pairing<'a, L: Listener> {
    connection: Option<tls::Connection<'a, Bearer<L::Transport>>>,
    listener: Option<L>,
    identity: &'a tls::Identity,
    key: [u8; 32],
    live: bool,
    paired: bool,
    show_code: bool,
    expires: Instant,
    handshake_deadline: Option<Instant>,
}

pub fn listen(services: BleServices, wake: Wake) -> Result<impl Listener, PairingError> {
    peripheral::open_services(services.legacy, services.notifications, wake)
        .map_err(PairingError::Ble)
}

impl<'a, L: Listener> Pairing<'a, L> {
    pub fn new(
        listener: L,
        identity: &'a tls::Identity,
        expires: Instant,
    ) -> Result<Self, PairingError> {
        let mut key = identity.pairing_key().map_err(PairingError::Tls)?;
        let pairing = Self::with_key(listener, identity, &key, expires, true);
        key.fill(0);
        pairing
    }

    /// Open a new bounded TLS lease with a caller-owned commissioned key.
    /// The caller controls credential custody and whether a local pairing
    /// action should reveal the code. A resumed lease never reveals it by
    /// default or carries an old connection across the expiry boundary.
    pub fn with_key(
        listener: L,
        identity: &'a tls::Identity,
        key: &[u8; 32],
        expires: Instant,
        show_code: bool,
    ) -> Result<Self, PairingError> {
        if key.iter().all(|byte| *byte == 0) {
            return Err(PairingError::Tls(tls::Error::InvalidInput));
        }
        Ok(Self {
            connection: None,
            listener: Some(listener),
            identity,
            key: *key,
            live: false,
            paired: false,
            show_code,
            expires,
            handshake_deadline: None,
        })
    }

    pub fn view(&self) -> BleView {
        if self.listener.is_none() {
            BleView {
                link: BleStatus::Unavailable,
                key: None,
            }
        } else if self.live {
            BleView {
                link: BleStatus::Connected,
                key: None,
            }
        } else if self.show_code {
            BleView {
                link: BleStatus::Pairing,
                key: Some(self.key),
            }
        } else if self.paired {
            BleView {
                link: BleStatus::Paired,
                key: None,
            }
        } else {
            BleView {
                link: BleStatus::Idle,
                key: None,
            }
        }
    }

    pub fn show_pairing_code(&mut self) {
        if !self.live && self.listener.is_some() {
            self.show_code = true;
        }
    }

    pub fn live(&self) -> bool {
        self.live
    }
    pub fn active(&self) -> bool {
        self.connection.is_some()
    }
    pub fn expires(&self) -> Instant {
        self.expires
    }
    pub fn notifying(&self) -> bool {
        self.listener.as_ref().is_some_and(Listener::notifying)
    }
    pub fn take_ready(&self) -> bool {
        self.listener.as_ref().is_some_and(Listener::take_ready)
    }
    pub fn idle_retry_at(&self) -> Option<Instant> {
        self.listener.as_ref().and_then(Listener::idle_retry_at)
    }
    pub fn notification_retry_at(&self, poll: Instant) -> Option<Instant> {
        self.listener
            .as_ref()
            .and_then(|listener| listener.notification_retry_at(poll))
    }
    pub fn connection(&self) -> Option<&tls::Connection<'a, Bearer<L::Transport>>> {
        self.connection
            .as_ref()
            .filter(|_| self.live && Instant::now() < self.expires)
    }
    pub fn connection_mut(&mut self) -> Option<&mut tls::Connection<'a, Bearer<L::Transport>>> {
        if self.expire(Instant::now()) {
            return None;
        }
        self.connection.as_mut().filter(|_| self.live)
    }

    pub fn retire(&mut self) {
        self.connection = None;
        self.handshake_deadline = None;
        self.live = false;
    }

    /// Expiry is terminal. Release the connection before its listener, clear
    /// the key and refuse additional accepts even if the owner calls poll again.
    pub fn expire(&mut self, now: Instant) -> bool {
        if now >= self.expires || self.listener.is_none() {
            self.retire();
            self.listener = None;
            self.key.fill(0);
            self.paired = false;
            self.show_code = false;
            true
        } else {
            false
        }
    }

    // TLS construction initializes a record buffer. Keep that scratch outside
    // the application protocol's service frame.
    #[inline(never)]
    fn accept_connection(&mut self, now: Instant) -> io::Result<()> {
        if let Some(stream) = self
            .listener
            .as_mut()
            .ok_or(io::ErrorKind::NotConnected)?
            .accept()
            .map_err(|_| io::ErrorKind::NotConnected)?
        {
            self.handshake_deadline = Some((now + HANDSHAKE_TIMEOUT).min(self.expires));
            self.connection = Some(self.identity.accept_pairing(Bearer(stream), &self.key)?);
        }
        Ok(())
    }

    pub fn poll(&mut self, now: Instant) -> io::Result<()> {
        if self.expire(now) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let result = self.progress(now);
        let completed = Instant::now().max(now);
        if self.expire(completed) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if self
            .handshake_deadline
            .is_some_and(|deadline| completed >= deadline)
        {
            self.retire();
            return Err(io::ErrorKind::TimedOut.into());
        }
        if self.live {
            self.handshake_deadline = None;
            self.paired = true;
            self.show_code = false;
        }
        if result.is_err() {
            self.retire();
        }
        result
    }

    fn progress(&mut self, now: Instant) -> io::Result<()> {
        if self
            .handshake_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.listener
            .as_mut()
            .ok_or(io::ErrorKind::NotConnected)?
            .service()?;
        if self.connection.is_none() {
            self.accept_connection(now)?;
        }
        if let Some(connection) = self.connection.as_mut() {
            self.live = connection.poll()?;
        }
        Ok(())
    }
}

impl<L: Listener> Drop for Pairing<'_, L> {
    fn drop(&mut self) {
        self.key.fill(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc, sync::Mutex, time::Duration};

    static TLS_TEST_LOCK: Mutex<()> = Mutex::new(());

    struct Peer(Rc<Cell<bool>>);
    impl Drop for Peer {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
    impl Read for Peer {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::WouldBlock.into())
        }
    }
    impl Write for Peer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Link for Peer {
        fn abort(&mut self) {}
    }

    struct TestListener {
        accepts: Rc<Cell<usize>>,
        retired: Rc<Cell<bool>>,
        peer_retired: Rc<Cell<bool>>,
    }
    impl Listener for TestListener {
        type Transport = Peer;
        fn accept(&mut self) -> Result<Option<Peer>, PeripheralError> {
            self.accepts.set(self.accepts.get() + 1);
            Ok((self.accepts.get() == 1).then(|| Peer(self.peer_retired.clone())))
        }
    }
    impl Drop for TestListener {
        fn drop(&mut self) {
            self.retired.set(self.peer_retired.get());
        }
    }

    #[test]
    fn stalled_handshake_releases_the_peer_without_expiring_pairing() {
        if !tls::Identity::SUPPORTS_PAIRING {
            return;
        }
        let _sdk = TLS_TEST_LOCK.lock().unwrap();
        let mut identity = tls::open().unwrap();
        identity.reserve_connection_buffers(1).unwrap();
        let accepts = Rc::new(Cell::new(0));
        let retired = Rc::new(Cell::new(false));
        let peer_retired = Rc::new(Cell::new(false));
        let listener = TestListener {
            accepts: accepts.clone(),
            retired: retired.clone(),
            peer_retired: peer_retired.clone(),
        };
        let now = Instant::now();
        let mut pairing = Pairing::new(listener, &identity, now + HANDSHAKE_TIMEOUT * 2).unwrap();
        pairing.poll(now).unwrap();
        assert!(pairing.active());
        assert!(pairing.connection().is_none());
        assert!(pairing.connection_mut().is_none());
        assert_eq!(
            pairing.poll(now + HANDSHAKE_TIMEOUT).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert!(peer_retired.get());
        assert!(!retired.get());
        assert_eq!(pairing.view().link, BleStatus::Pairing);
        pairing.poll(now + HANDSHAKE_TIMEOUT).unwrap();
        assert_eq!(accepts.get(), 2);
    }

    #[test]
    fn resumed_lease_never_exposes_the_key_without_local_pairing_action() {
        if !tls::Identity::SUPPORTS_PAIRING {
            return;
        }
        let _sdk = TLS_TEST_LOCK.lock().unwrap();
        let identity = tls::open().unwrap();
        let listener = TestListener {
            accepts: Rc::new(Cell::new(0)),
            retired: Rc::new(Cell::new(false)),
            peer_retired: Rc::new(Cell::new(false)),
        };
        let key = [7; 32];
        let expires = Instant::now() + Duration::from_secs(30);
        let mut pairing = Pairing::with_key(listener, &identity, &key, expires, false).unwrap();
        assert!(
            pairing.view()
                == BleView {
                    link: BleStatus::Idle,
                    key: None
                }
        );
        pairing.show_pairing_code();
        assert!(
            pairing.view()
                == BleView {
                    link: BleStatus::Pairing,
                    key: Some(key)
                }
        );
        assert!(pairing.expire(expires));
        assert!(pairing.view().key.is_none());
        assert_eq!(pairing.view().link, BleStatus::Unavailable);
    }

    #[test]
    fn expiry_retires_listener_and_refuses_new_peers() {
        if !tls::Identity::SUPPORTS_PAIRING {
            return;
        }
        let _sdk = TLS_TEST_LOCK.lock().unwrap();
        let mut identity = tls::open().unwrap();
        identity.reserve_connection_buffers(1).unwrap();
        let accepts = Rc::new(Cell::new(0));
        let retired = Rc::new(Cell::new(false));
        let peer_retired = Rc::new(Cell::new(false));
        let listener = TestListener {
            accepts: accepts.clone(),
            retired: retired.clone(),
            peer_retired: peer_retired.clone(),
        };
        let now = Instant::now();
        let expires = now + Duration::from_secs(1);
        let mut pairing = Pairing::new(listener, &identity, expires).unwrap();
        pairing.poll(now).unwrap();
        assert_eq!(accepts.get(), 1);
        assert!(pairing.active());
        assert!(!peer_retired.get());
        assert!(pairing.view().key.is_some());
        assert_eq!(
            pairing.poll(expires).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert!(peer_retired.get());
        assert!(retired.get());
        assert_eq!(pairing.view().link, BleStatus::Unavailable);
        assert!(pairing.view().key.is_none());
        assert!(pairing.poll(expires).is_err());
        assert_eq!(accepts.get(), 1);
    }
}
