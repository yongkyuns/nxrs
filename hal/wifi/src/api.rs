//! Wi-Fi station control, not sockets or a replacement network stack.
#![forbid(unsafe_code)]

use core::fmt;
pub use messaging::{DeliveryError, Rejected};
use radio_types::BoundedBytes;
pub use radio_types::{OperationId, RequestId, SessionId};

/// Failures reported by the selected radio provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The requested operation is unsupported.
    Unsupported,
    /// Another incompatible operation is still active.
    Busy,
    /// The native radio has exhausted its available working resources.
    ResourceExhausted,
    /// The radio or provider is currently unavailable.
    Unavailable,
    /// Required operating-system permission was denied.
    PermissionDenied,
    /// Association was rejected because authentication failed.
    AuthenticationFailed,
    /// The requested network or security configuration is invalid.
    InvalidConfig,
    /// The requested operation exceeded its deadline.
    Timeout,
    /// The provider received an unexpected or invalid protocol response.
    Protocol,
    /// A native radio or transport operation failed.
    Io,
}

/// SSIDs are bytes, not necessarily UTF-8. Hidden scan results use None.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ssid(BoundedBytes<32>);

impl Ssid {
    /// Validate and copy 1–32 SSID bytes into bounded storage.
    pub fn new(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.is_empty() {
            return Err(Error::InvalidConfig);
        }
        BoundedBytes::new(bytes)
            .map(Self)
            .ok_or(Error::InvalidConfig)
    }

    /// Borrow the original SSID bytes without UTF-8 conversion.
    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_slice()
    }
}

/// WPA2 Personal passphrase, not a raw hexadecimal PSK. No Clone/Copy or
/// revealing Debug implementation. This is not a guaranteed-zeroization type.
pub struct Passphrase {
    bytes: BoundedBytes<63>,
}

impl Passphrase {
    /// Validate and copy 8–63 printable ASCII passphrase bytes.
    pub fn new(value: &str) -> Result<Self, Error> {
        if !(8..=63).contains(&value.len())
            || !value.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
        {
            return Err(Error::InvalidConfig);
        }
        Ok(Self {
            bytes: BoundedBytes::new(value.as_bytes()).unwrap(),
        })
    }

    /// Provider-only use when passing credentials to the native stack.
    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.as_slice()
    }
}

impl fmt::Debug for Passphrase {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Passphrase([redacted])")
    }
}

/// Reported access-point security type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Security {
    /// Network without authentication.
    Open,
    /// WPA2 Personal authentication.
    Wpa2Personal,
    /// Security type outside the supported open and WPA2 Personal variants.
    Other,
}

/// Credentials supplied for a station association.
#[derive(Debug)]
pub enum Credentials {
    /// Join an open access point.
    Open,
    /// Join using the supplied WPA2 Personal passphrase.
    Wpa2Personal(Passphrase),
}

/// Policy for native storage of network credentials.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialStorage {
    /// Do not save network credentials or profiles. The default for `open`.
    Volatile,
    /// Permit OS-managed storage. Credentials may remain after a failed join,
    /// disconnect or shutdown; this API cannot promise to remove them.
    /// Providers that support volatile joins may continue to use them.
    SystemManaged,
}

/// Radio operations supported by the selected provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// Whether discovery scans are supported.
    pub scan: bool,
    /// Whether the provider admits open-network association.
    pub open_network: bool,
    /// Whether the provider admits WPA2 Personal association.
    pub wpa2_personal: bool,
    /// Native join behavior, even when joining is disabled by the chosen policy.
    pub credential_storage: CredentialStorage,
}

/// Station commands admitted by the selected provider.
#[derive(Debug)]
pub enum Command {
    /// Scan for available access points.
    Scan,
    /// Associate with the selected network.
    Connect {
        /// SSID bytes identifying the desired network.
        ssid: Ssid,
        /// Credentials required by the network.
        credentials: Credentials,
    },
    /// Disconnect the station from its current network.
    Disconnect,
}

/// One command correlated with its provider session and operation ID.
#[derive(Debug)]
pub struct Request {
    /// Identity of this request within the provider session.
    pub id: RequestId,
    /// Command to submit to the provider.
    pub command: Command,
}

/// One access-point observation from a scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessPoint {
    /// SSID, or `None` for a hidden network.
    pub ssid: Option<Ssid>,
    /// Reported network authentication scheme.
    pub security: Security,
    /// Received signal strength in dBm, when available.
    pub rssi_dbm: Option<i16>,
}

/// Addressed means usable IP configuration was observed, not Internet access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkState {
    /// The provider cannot currently determine link state.
    Unknown,
    /// No station association is established.
    Disconnected,
    /// Station associated with an access point.
    Associated,
    /// Station associated with an assigned IP address.
    Addressed,
}

/// Stopped means native session cleanup is complete and no more operation or
/// data events will be produced. Its final status notification may still be
/// running or about to run. Keep sink-owned resources alive until [`Wifi::finish`]
/// succeeds; only that boundary guarantees delivery callbacks and workers have
/// retired. Failed retains the fault but does not establish native cleanup.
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

/// Successful completion of a Wi-Fi command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Completion {
    /// `truncated` also covers a bounded native source that cannot certify an
    /// exhaustive result. `reported` counts only admitted discovery items.
    Scan {
        /// Number of scan results reported to the caller.
        reported: u32,
        /// Whether the provider omitted scan results due to capacity or delivery limits.
        truncated: bool,
    },
    /// Requested association completed.
    Connected,
    /// Requested disconnection completed.
    Disconnected,
}

/// Status, association, scan result or operation completion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    /// The provider's lifecycle status changed.
    Status(ProviderStatus),
    /// The retained station link state changed.
    LinkChanged(LinkState),
    /// One access point found during a scan.
    ScanResult {
        /// Identity of the scan operation that produced the result.
        operation: OperationId,
        /// Observed access-point description.
        access_point: AccessPoint,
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

/// Provider acquisition installs the typed sink before enabling callbacks.
/// Admission and observation return promptly. Blocking OS calls belong to
/// provider workers; `finish` is the explicit blocking teardown exception.
/// Link/status events are ordered within their traffic class. Scan results and
/// their completion must share one FIFO class; priority selection must not let
/// completion overtake results. Link snapshots remain authoritative even after
/// a caller's timeout. Admission Err accepts nothing and returns the original
/// owned command. The copyable request identity remains with the caller.
/// Each accepted operation emits one completion unless the session stops/fails.
/// No API here changes adapter power implicitly. Joining never persists
/// credentials unless the caller explicitly permits OS-managed storage.
pub trait Wifi {
    /// Immutable for this object's lifetime, including stopping/failure.
    fn session(&self) -> SessionId;
    /// Report operations supported by the provider.
    fn capabilities(&self) -> Capabilities;
    /// OS network interface owned by this provider, when available.
    fn interface_index(&self) -> Option<core::num::NonZeroU32> {
        None
    }
    /// Sticky state permits recovery when a terminal event could not be queued.
    /// Providers must arrange a wakeup or retain rejected important events;
    /// callers must not have to periodically poll this snapshot.
    fn status(&self) -> ProviderStatus;
    /// First terminal failure, retained through Stopped and worker reclamation.
    fn fault(&self) -> Option<Error>;
    /// Try to admit the request; return the original command and typed provider error if
    /// rejected.
    fn submit(&mut self, request: Request) -> Result<(), Rejected<Command, Error>>;
    /// Independent of ordinary admission capacity; retryable on native failure.
    /// Stops this session, not unrelated OS-managed radio users. It does not
    /// imply disassociation; use the explicit Disconnect command for that.
    fn request_stop(&mut self) -> Result<(), Error>;
    /// Explicit teardown after Stopped. Success guarantees that delivery
    /// callbacks have returned, their captures have been released, and provider
    /// workers have joined. Keep sink-owned resources alive until success.
    /// May block; never call from normal service dispatch or from the sink.
    /// On error the caller retains the provider and its failure for inspection.
    fn finish(&mut self) -> Result<(), Error>;
}

/// Exclusive maintenance owner for an otherwise unused Wi-Fi interface.
/// Keep this owner alive throughout operations that require radio quiescence.
/// Ordinary session Stop retains its existing semantics.
pub trait QuiescenceControl {
    /// Stop native radio activity and verify interface-down state. Idempotent
    /// after success. This does not establish quiescence of other peripherals.
    fn quiesce(&mut self) -> Result<(), Error>;
    /// Restore interface availability, without associating or configuring IP.
    /// Keep the startup watchdog armed until this succeeds.
    fn resume(&mut self) -> Result<(), Error>;
}

#[cfg(test)]
extern crate std;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssids_are_bounded_bytes() {
        assert!(Ssid::new(&[]).is_err());
        assert!(Ssid::new(&[0; 33]).is_err());
        assert_eq!(Ssid::new(&[0xff, 0]).unwrap().as_bytes(), &[0xff, 0]);
    }

    #[test]
    fn credentials_validate_without_debug_leaks() {
        assert!(Passphrase::new("short").is_err());
        assert!(Passphrase::new(&"x".repeat(64)).is_err());
        assert!(Passphrase::new("1234567\n").is_err());
        let credentials = Credentials::Wpa2Personal(Passphrase::new("test-only-password").unwrap());
        assert!(!std::format!("{credentials:?}").contains("test-only-password"));
    }
}
