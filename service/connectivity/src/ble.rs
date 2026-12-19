//! Generic authenticated BLE byte-stream session. The application supplies
//! UUIDs and a TLS identity; the existing execution owner supplies wait turns.
use ble::peripheral;
use std::{
    io::{self, Read, Write},
    time::Instant,
};

pub use ble::peripheral::{Link, Listener};
pub use ble::{peripheral::Service, Error as PeripheralError, Uuid};

/// Pairing requires both a BLE peripheral and an available TLS provider.
pub const AVAILABLE: bool = peripheral::AVAILABLE && tls::Identity::SUPPORTS_PAIRING;

/// Legacy polling and notification-capable BLE byte-stream UUID triples.
#[derive(Clone, Copy)]
pub struct BleServices {
    pub pairing: peripheral::Service,
    pub telemetry: peripheral::Service,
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

/// Retire the TLS stream before the listener that owns its native resources.
pub struct Pairing<'a, L: Listener> {
    connection: Option<tls::Connection<'a, Bearer<L::Transport>>>,
    listener: L,
    identity: &'a tls::Identity,
    key: [u8; 32],
    live: bool,
    paired: bool,
    expires: Instant,
}

pub fn listen(services: BleServices) -> Result<impl Listener, PairingError> {
    peripheral::open_with_notifications(services.pairing, services.telemetry)
        .map_err(PairingError::Ble)
}

impl<'a, L: Listener> Pairing<'a, L> {
    pub fn new(
        listener: L,
        identity: &'a tls::Identity,
        expires: Instant,
    ) -> Result<Self, PairingError> {
        Ok(Self {
            connection: None,
            listener,
            identity,
            key: identity.pairing_key().map_err(PairingError::Tls)?,
            live: false,
            paired: false,
            expires,
        })
    }

    pub fn view(&self) -> BleView {
        if self.live {
            BleView {
                link: BleStatus::Connected,
                key: None,
            }
        } else if self.paired {
            BleView {
                link: BleStatus::Paired,
                key: None,
            }
        } else {
            BleView {
                link: BleStatus::Pairing,
                key: Some(self.key),
            }
        }
    }

    pub fn show_pairing_code(&mut self) {
        if !self.live {
            self.paired = false;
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
        self.listener.notifying()
    }
    pub fn take_ready(&self) -> bool {
        self.listener.take_ready()
    }
    pub fn idle_retry_at(&self) -> Option<Instant> {
        self.listener.idle_retry_at()
    }
    pub fn notification_retry_at(&self, poll: Instant) -> Option<Instant> {
        self.listener.notification_retry_at(poll)
    }
    pub fn connection(&self) -> Option<&tls::Connection<'a, Bearer<L::Transport>>> {
        self.connection.as_ref()
    }
    pub fn connection_mut(&mut self) -> Option<&mut tls::Connection<'a, Bearer<L::Transport>>> {
        self.connection.as_mut().filter(|_| self.live)
    }

    pub fn retire(&mut self) {
        self.connection = None;
        self.live = false;
    }

    // TLS construction initializes a record buffer. Keep that scratch outside
    // the application protocol's service frame.
    #[inline(never)]
    fn accept_connection(&mut self) -> io::Result<()> {
        if let Some(stream) = self
            .listener
            .accept()
            .map_err(|_| io::ErrorKind::NotConnected)?
        {
            self.connection = Some(self.identity.accept_pairing(Bearer(stream), &self.key)?);
        }
        Ok(())
    }

    pub fn poll(&mut self) -> io::Result<()> {
        self.listener.service()?;
        if self.connection.is_none() {
            self.accept_connection()?;
        }
        if let Some(connection) = self.connection.as_mut() {
            self.live = connection.poll()?;
            if self.live {
                self.paired = true;
            }
        }
        Ok(())
    }
}

impl<L: Listener> Drop for Pairing<'_, L> {
    fn drop(&mut self) {
        self.key.fill(0);
    }
}
