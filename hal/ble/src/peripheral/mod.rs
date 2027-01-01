//! One ordered, nonblocking byte stream per BLE central. The service UUIDs
//! identify the transport, while authentication belongs to the consumer.
use crate::{Error, Uuid};
use std::io::{Read, Write};
use std::time::Instant;

/// Whether the selected provider implements BLE peripheral operation.
pub const AVAILABLE: bool = crate::platform::PERIPHERAL_AVAILABLE;

/// Owned nonblocking BLE peripheral byte transport.
pub trait Link: Read + Write {
    /// Abort the connection and request native retirement.
    fn abort(&mut self);

    /// Confirm that the current connection has no input bytes at this instant.
    /// A fault, a stale connection or an unknown queue state returns false.
    fn input_is_empty(&self) -> bool {
        false
    }
}

/// Listener that admits peripheral connections for caller-owned byte I/O.
pub trait Listener {
    /// Transport produced for an accepted peer.
    type Transport: Link;
    /// Take an admitted connection if one is ready, without waiting.
    fn accept(&mut self) -> Result<Option<Self::Transport>, Error>;
    /// Stop advertising and wait for native link retirement before a caller
    /// enters hardware maintenance. A successful shutdown retires this
    /// listener permanently. Ordinary Drop remains best effort.
    fn shutdown(&mut self, _deadline: Instant) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
    /// Whether the central has subscribed to the egress characteristic.
    fn notifying(&self) -> bool {
        false
    }
    /// Preferred maximum ordered-stream bytes carried by one notification,
    /// after the provider's framing. Unknown or unavailable is `None`.
    /// Advisory only: writes keep their nonblocking byte-stream contract.
    fn notification_payload_capacity(&self) -> Option<usize> {
        None
    }
    /// Consume a readiness hint that may have woken the thread that opened
    /// this listener. The owner still drives retry deadlines.
    fn take_ready(&self) -> bool {
        false
    }
    /// The next retry needed while no accepted connection is active.
    fn idle_retry_at(&self) -> Option<Instant> {
        None
    }
    /// The next time an active notification transport needs servicing without
    /// a readiness hint. None requires reliable event delivery and no pending
    /// retry. Providers that need polling default to the caller's bound.
    fn notification_retry_at(&self, poll: Instant) -> Option<Instant> {
        Some(poll)
    }
    /// Progress bounded transport work from the owner's existing wait loop.
    fn service(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// UUIDs for one version of the byte-stream service, in display byte order.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Service {
    /// Advertised service UUID.
    pub uuid: Uuid,
    /// Characteristic UUID used for bytes entering the peripheral.
    pub ingress: Uuid,
    /// Characteristic UUID used for bytes leaving the peripheral.
    pub egress: Uuid,
}

/// A coalesced task-context wake. Callback implementations must be bounded
/// and must return without waiting on the listener. The thread variant avoids
/// a callback allocation for the common parked owner.
pub enum Wake {
    /// Wake the existing owner task by unparking its thread.
    Thread(std::thread::Thread),
    /// Invoke a task-context wake callback that returns promptly.
    Callback(Box<dyn Fn() + Send + Sync + 'static>),
}

/// Advertise the supplied byte-stream services and notify the chosen owner.
/// A central selects one transport per connection.
pub fn open_services(
    legacy: Service,
    notifications: Option<Service>,
    wake: Wake,
) -> Result<impl Listener, Error> {
    crate::platform::open_peripheral(legacy, notifications, wake)
}

/// Advertise one service with a write-with-response ingress and a read egress
/// characteristic. UUIDs use the conventional (display) byte order.
pub fn open(service: Uuid, ingress: Uuid, egress: Uuid) -> Result<impl Listener, Error> {
    open_services(
        Service {
            uuid: service,
            ingress,
            egress,
        },
        None,
        Wake::Thread(std::thread::current()),
    )
}

/// Advertise a notification service while retaining the original read service
/// in the scan response. The central selects one transport per connection by
/// subscribing to notifications or transferring bytes through the legacy service.
/// Changing the selected transport retires the connection.
/// Notifications prefix ciphertext with a little-endian 32-bit byte offset.
/// The ingress accepts acknowledged writes with a leading zero byte for data
/// and write commands with a leading one byte and the next contiguous offset
/// for cumulative acknowledgment. Unacknowledged bytes remain eligible for replay.
pub fn open_with_notifications(
    legacy: Service,
    notifications: Service,
) -> Result<impl Listener, Error> {
    open_services(
        legacy,
        Some(notifications),
        Wake::Thread(std::thread::current()),
    )
}
