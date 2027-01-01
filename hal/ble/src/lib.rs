//! Scan for Bluetooth Low Energy (BLE) peers or use the remote GATT interfaces.
//!
//! [`open`] acquires a selected provider with a task-context event sink.
//! Drive the returned [`Controller`] with events and monotonic deadlines.
//! The controller tracks one native operation at a time; a caller timeout
//! does not release a still-active native operation. The provider owns
//! native resource retirement. The `peripheral` feature adds local GATT
//! server and connection interfaces.
#![cfg_attr(target_os = "none", no_std)]
#![deny(unsafe_code)]

mod api;
pub use api::{
    Ble, Capabilities, Command, Completion, DeliveryError, Error, Event, EventKind, OperationId,
    PeerId, ProviderStatus, Rejected, Request, RequestId, SessionId, Uuid,
};
mod controller;
pub use controller::{Controller, ControllerError, Outcome, Update};
pub mod gatt;
mod platform;

/// Open the selected BLE provider, or return `Unsupported` when unbound.
pub fn open<S>(sink: S) -> Result<Controller<impl Ble + Send>, Error>
where
    S: FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static,
{
    platform::open(sink).map(Controller::new)
}

#[cfg(feature = "peripheral")]
pub mod peripheral;
