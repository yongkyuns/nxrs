//! Portable caller-owned connectivity sessions.
#![forbid(unsafe_code)]

#[cfg(feature = "ble")]
pub mod ble;

#[cfg(feature = "ip")]
mod endpoint;
#[cfg(feature = "ip")]
pub use endpoint::Endpoint;
#[cfg(feature = "ip")]
mod error;
#[cfg(feature = "ip")]
mod ip;
#[cfg(feature = "ip")]
pub use error::{Error, ErrorKind};
#[cfg(feature = "ip")]
pub use ip::{
    configured, open, open_cellular, open_wifi, AdmittedRoute, Config, LinkState, Route,
    RoutePolicy, Routes, Session, Status, WifiAuth,
};

#[cfg(feature = "cellular")]
mod cellular_link;
#[cfg(feature = "wifi")]
mod wifi_link;

// A lifetime identity is allocated once, after admitting an IP session or
// authenticating a BLE peer. Exhaustion refuses admission instead of reusing
// a retired identity.
#[cfg(any(feature = "ip", feature = "ble"))]
fn next_session_id() -> Option<std::num::NonZeroU32> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(1);
    NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .ok()
        .and_then(std::num::NonZeroU32::new)
}
