//! Host tests of the native provider; only its private SPI control is replaced.
#[cfg(all(unix, not(target_os = "nuttx")))]
#[path = "platform/nuttx/ili9342c_spi.rs"]
mod provider;
