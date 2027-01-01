//! Portable BLE scan API; no controller addresses or OS handles.
#![forbid(unsafe_code)]

pub use messaging::{DeliveryError, Rejected};
pub use radio_types::{OperationId, RequestId, SessionId};

/// Provider-issued, session-local identity; not a Bluetooth MAC address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerId(pub u64);

/// Canonical 128-bit UUID in network byte order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Uuid(pub [u8; 16]);

/// Failures reported by the selected radio provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The requested operation is unsupported.
    Unsupported,
    /// Another incompatible operation is still active.
    Busy,
    /// The radio or provider is currently unavailable.
    Unavailable,
    /// Required operating-system permission was denied.
    PermissionDenied,
    /// A command value is invalid for this provider.
    InvalidValue,
    /// The requested operation exceeded its deadline.
    Timeout,
    /// A native radio or transport operation failed.
    Io,
}

/// Radio operations supported by the selected provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// Whether discovery scans are supported.
    pub scan: bool,
}

/// Scan commands accepted by the provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Begin discovering nearby advertising peers.
    StartScan {
        /// Optional service UUID to filter discovery results.
        service: Option<Uuid>,
    },
    /// Stop the active scan.
    StopScan,
}

/// One command correlated with its provider session and operation ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    /// Identity of this request within the provider session.
    pub id: RequestId,
    /// Command to submit to the provider.
    pub command: Command,
}

/// Lifecycle state of the acquired BLE provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderStatus {
    /// The provider is initializing.
    Starting,
    /// The provider can admit supported commands.
    Ready,
    /// Retirement has started.
    Stopping,
    /// The provider has stopped and no new commands are admitted.
    Stopped,
    /// The provider reports a terminal error.
    Failed(Error),
}

/// Successful outcome of a scan command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Completion {
    /// The scan-start operation succeeded.
    ScanStarted,
    /// The scan-stop operation succeeded.
    ScanStopped,
}

/// Events published by the BLE scan provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    /// The provider's lifecycle status changed.
    Status(ProviderStatus),
    /// A peer was discovered during scanning.
    Discovered {
        /// Session-local peer identity for the advertisement.
        peer: PeerId,
        /// Received signal strength in dBm, when the provider supplies it.
        rssi_dbm: Option<i16>,
    },
    /// The bounded peer table filled during this scan; further new peers are omitted.
    DiscoveryLimited {
        /// Capacity of the bounded discovery table.
        limit: u16,
    },
    /// A submitted native operation completed.
    Completed {
        /// Operation identity within the provider session.
        operation: OperationId,
        /// Successful completion or provider-reported error.
        result: Result<Completion, Error>,
    },
}

/// Provider event carrying its acquisition session identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    /// Session that owns the event; reject events from retired sessions.
    pub session: SessionId,
    /// Event payload.
    pub kind: EventKind,
}

/// Nonblocking scan admission and quiescent-stop contract. A timed-out request
/// retains its operation slot until native completion or provider shutdown.
pub trait Ble {
    /// Return the current acquisition session identity.
    fn session(&self) -> SessionId;
    /// Report operations supported by the provider.
    fn capabilities(&self) -> Capabilities;
    /// Return the provider's retained lifecycle status.
    fn status(&self) -> ProviderStatus;
    /// First terminal failure, retained independently of the current status.
    fn fault(&self) -> Option<Error>;
    /// Attempt to admit one command. On rejection return the original request and error.
    fn submit(&mut self, request: Request) -> Result<(), Rejected<Request, Error>>;
    /// Request native provider retirement; observe completion before releasing resources.
    fn request_stop(&mut self) -> Result<(), Error>;
    /// Reclaim worker resources after Stopped confirms callbacks are quiescent.
    fn finish(&mut self) -> Result<(), Error>;
}
