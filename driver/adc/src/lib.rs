//! ADC sample I/O through the NuttX ADC character device.
//!
//! On NuttX, open the BSP-registered ADC endpoint with `Adc::open`, then
//! read individual [`Sample`] values. Reads from an empty FIFO report
//! `WouldBlock`. Use software triggering only on endpoints that support
//! it. The endpoint determines sample units and channel IDs.
#![deny(unsafe_code)]

/// One ADC conversion from the configured character device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sample {
    /// Native channel number supplied by the ADC driver.
    pub channel: u8,
    /// Native driver units. The endpoint determines whether this is a
    /// converter count or a calibrated value.
    pub value: i32,
}

#[cfg(target_os = "nuttx")]
mod platform;
#[cfg(target_os = "nuttx")]
pub use platform::nuttx::Adc;
