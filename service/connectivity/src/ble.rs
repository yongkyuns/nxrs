//! Generic authenticated BLE byte-stream session. The application supplies
//! UUIDs and a TLS identity; the existing execution owner supplies wait turns.
pub mod relay;
#[cfg(feature = "ble-transfer")]
pub mod transfer;

use ble::peripheral;
use std::{
    io::{self, Read, Write},
    num::NonZeroU32,
    time::{Duration, Instant},
};

pub use ble::peripheral::{Link, Listener, Wake};
pub use ble::{peripheral::Service, Error as PeripheralError, Uuid};

/// Pairing requires both a BLE peripheral and an available TLS provider.
pub const AVAILABLE: bool = peripheral::AVAILABLE && tls::Identity::SUPPORTS_PAIRING;

/// Legacy polling and notification-capable BLE byte-stream UUID triples.
#[derive(Clone, Copy)]
pub struct BleServices {
    /// UUIDs for the legacy polling transport.
    pub legacy: Service,
    /// Optional UUIDs for the notification-capable transport.
    pub notifications: Option<Service>,
}

/// BLE state only. It does not describe a collector, modem or map relay.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BleStatus {
    /// No active peer or visible pairing code.
    Idle,
    /// A local pairing code is available for presentation.
    Pairing,
    /// A peer has paired previously but is currently disconnected.
    Paired,
    /// An authenticated peer is connected.
    Connected,
    /// The session could not open, has expired or has stopped.
    Unavailable,
}

/// Pairing presentation state. The caller uses Idle before a session is opened
/// and Unavailable when opening fails or its owner stops.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct BleView {
    /// Current BLE pairing presentation state.
    pub link: BleStatus,
    /// Temporary secret for local pairing-code presentation, when explicitly shown.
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
    /// Opening the BLE listener failed.
    Ble(ble::Error),
    /// TLS pairing-key creation or validation failed.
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

/// Adapter that exposes the owned BLE link as a byte stream to TLS.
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
    peer: Option<NonZeroU32>,
    paired: bool,
    show_code: bool,
    expires: Instant,
    handshake_deadline: Option<Instant>,
}

/// Open the configured peripheral service endpoints with the supplied owner wake mechanism.
pub fn listen(services: BleServices, wake: Wake) -> Result<impl Listener, PairingError> {
    peripheral::open_services(services.legacy, services.notifications, wake)
        .map_err(PairingError::Ble)
}

impl<'a, L: Listener> Pairing<'a, L> {
    /// Open a finite pairing lifetime with a newly generated secret and visible local pairing
    /// code.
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
            peer: None,
            paired: false,
            show_code,
            expires,
            handshake_deadline: None,
        })
    }

    /// Whether the native listener is admitted and its lease has not expired.
    /// A remembered pairing key can be listening without a connected peer.
    pub fn is_listening(&self) -> bool {
        self.listener.is_some() && Instant::now() < self.expires
    }

    /// Read the current pairing presentation state without revealing a key outside pairing
    /// mode.
    pub fn view(&self) -> BleView {
        if !self.is_listening() {
            BleView {
                link: BleStatus::Unavailable,
                key: None,
            }
        } else if self.peer.is_some() {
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

    /// Reveal the pairing code while the listener remains valid and no authenticated peer is
    /// connected.
    pub fn show_pairing_code(&mut self) {
        if self.peer.is_none() && self.listener.is_some() && Instant::now() < self.expires {
            self.show_code = true;
        }
    }

    /// The current authenticated connection lifetime. This identifier changes
    /// on every successful handshake, including re-pairing or reconnection
    /// with the same temporary secret. It is not a permanent peer identity.
    /// It is absent after expiry, even before the next owner poll.
    pub fn authenticated_peer(&self) -> Option<NonZeroU32> {
        self.peer.filter(|_| Instant::now() < self.expires)
    }

    /// Whether an authenticated peer is currently connected within the pairing lifetime.
    pub fn live(&self) -> bool {
        self.authenticated_peer().is_some()
    }
    /// Whether a transport connection is retained, including an in-progress handshake.
    pub fn active(&self) -> bool {
        self.connection.is_some()
    }
    /// Absolute monotonic expiry of the pairing secret and listener.
    pub fn expires(&self) -> Instant {
        self.expires
    }
    /// Whether the selected peripheral listener supplies notification-based delivery.
    pub fn notifying(&self) -> bool {
        self.listener.as_ref().is_some_and(Listener::notifying)
    }
    /// Preferred ciphertext payload per notification on the current link.
    pub fn notification_payload_capacity(&self) -> Option<usize> {
        self.listener
            .as_ref()
            .and_then(Listener::notification_payload_capacity)
    }
    /// Consume a coalesced progress hint from the listener.
    pub fn take_ready(&self) -> bool {
        self.listener.as_ref().is_some_and(Listener::take_ready)
    }
    /// Return the polling fallback deadline if the listener needs one.
    pub fn idle_retry_at(&self) -> Option<Instant> {
        self.listener.as_ref().and_then(Listener::idle_retry_at)
    }
    /// Return the next deadline for blocked notification progress relative to the supplied poll
    /// instant.
    pub fn notification_retry_at(&self, poll: Instant) -> Option<Instant> {
        self.listener
            .as_ref()
            .and_then(|listener| listener.notification_retry_at(poll))
    }
    /// Borrow the connection only while the peer is authenticated and the session is valid.
    pub fn connection(&self) -> Option<&tls::Connection<'a, Bearer<L::Transport>>> {
        self.connection.as_ref().filter(|_| self.live())
    }
    /// Mutably borrow a currently authenticated connection, retiring it if the lifetime
    /// expired.
    pub fn connection_mut(&mut self) -> Option<&mut tls::Connection<'a, Bearer<L::Transport>>> {
        if self.expire(Instant::now()) {
            return None;
        }
        self.connection.as_mut().filter(|_| self.peer.is_some())
    }

    /// Borrow the authenticated stream and its transport owner together.
    /// An exclusive protocol must keep calling Listener::service while it
    /// waits on nonblocking TLS I/O; dropping out of the normal poll loop
    /// otherwise leaves acknowledged BLE notifications queued.
    pub fn connection_and_listener_mut(
        &mut self,
    ) -> Option<(&mut tls::Connection<'a, Bearer<L::Transport>>, &mut L)> {
        if self.expire(Instant::now()) || self.peer.is_none() {
            return None;
        }
        Some((self.connection.as_mut()?, self.listener.as_mut()?))
    }

    /// Release the current connection and handshake state while retaining the listener until
    /// expiry.
    pub fn retire(&mut self) {
        self.connection = None;
        self.handshake_deadline = None;
        self.peer = None;
    }

    /// End the paired stream and verify native peripheral retirement before
    /// hardware maintenance. The listener remains owned on failure.
    pub fn shutdown(&mut self, deadline: Instant) -> Result<(), ble::Error> {
        self.retire();
        if let Some(listener) = self.listener.as_mut() {
            listener.shutdown(deadline)?;
        }
        self.listener = None;
        self.key.fill(0);
        Ok(())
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

    /// Advance acceptance, handshake, and retirement on the owner task at the given instant.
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
        let authenticated = match result {
            Ok(authenticated) => authenticated,
            Err(error) => {
                self.retire();
                return Err(error);
            }
        };
        if authenticated && self.peer.is_none() {
            let Some(peer) = crate::next_session_id() else {
                self.retire();
                return Err(io::ErrorKind::ConnectionAborted.into());
            };
            self.peer = Some(peer);
            self.handshake_deadline = None;
            self.paired = true;
            self.show_code = false;
        }
        Ok(())
    }

    fn progress(&mut self, now: Instant) -> io::Result<bool> {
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
        match self.connection.as_mut() {
            Some(connection) => Ok(connection.poll()?),
            None => Ok(false),
        }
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
        assert!(pairing.authenticated_peer().is_none());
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
        assert!(pairing.is_listening());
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
        assert!(!pairing.is_listening());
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
        // The owner may have been delayed. Do not expose the expired key
        // even before the next service turn retires the listener.
        pairing.expires = Instant::now();
        assert_eq!(pairing.view().link, BleStatus::Unavailable);
        assert!(pairing.view().key.is_none());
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
