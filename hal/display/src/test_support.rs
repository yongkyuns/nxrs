//! Host tests of the native provider; only its private SPI control is replaced.
#[cfg(all(unix, not(target_os = "nuttx")))]
#[path = "platform/nuttx/mod.rs"]
mod provider;
