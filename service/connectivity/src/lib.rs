//! Portable caller-owned connectivity sessions.
#![forbid(unsafe_code)]

#[cfg(feature = "ble")]
pub mod ble;

#[cfg(feature = "ip")]
mod ip;
#[cfg(feature = "ip")]
pub use ip::{
    open, open_cellular, open_wifi, Config, Error, LinkState, Route, Session, Status,
    WIFI_CONFIGURED,
};

#[cfg(feature = "cellular")]
mod cellular_link;
#[cfg(feature = "wifi")]
mod wifi_link;
