//! Blocking hardware timing for synchronous embedded-hal drivers.
#![forbid(unsafe_code)]

use embedded_hal::delay::DelayNs;
use std::time::Duration;

/// Suspend the calling task for at least the requested hardware interval.
/// The effective resolution is determined by the OS timer configuration.
pub struct Delay;

impl DelayNs for Delay {
    fn delay_ns(&mut self, ns: u32) {
        if ns != 0 {
            std::thread::sleep(Duration::from_nanos(u64::from(ns)));
        }
    }
}
