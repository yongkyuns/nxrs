//! Portable caller-owned connectivity sessions.
#![forbid(unsafe_code)]

#[cfg(feature = "ble")]
pub mod ble;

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
