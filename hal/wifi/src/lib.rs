//! Scan for networks and manage Wi-Fi association.
//!
//! Use [`open`] with a task-context event sink and drive the returned
//! [`Controller`] using events and monotonic deadlines. [`Reconnector`]
//! supplies retry policy. The `managed` feature adds an owned station
//! session. Once IP connectivity is available, use ordinary Rust sockets.
//! Link state alone cannot establish a peer's availability.
#![cfg_attr(target_os = "none", no_std)]
#![deny(unsafe_code)]

mod api;
pub use api::{
    AccessPoint, Capabilities, Command, Completion, CredentialStorage, Credentials, DeliveryError,
    Error, Event, EventKind, LinkState, OperationId, Passphrase, ProviderStatus, QuiescenceControl,
    Rejected, Request, RequestId, Security, SessionId, Ssid, Wifi,
};
mod controller;
pub use controller::{Controller, ControllerError, Outcome, Update};
mod platform;
mod reconnect;
pub use reconnect::{ReconnectError, ReconnectStats, Reconnector};

mod acquisition;
pub use acquisition::{open, open_for_quiescence, open_with_storage};

#[cfg(feature = "managed")]
mod managed;
#[cfg(feature = "managed")]
pub use managed::{open_station, Station, StationState, StationStatus};
