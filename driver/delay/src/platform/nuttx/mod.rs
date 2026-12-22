use embedded_hal::delay::DelayNs;
use std::time::Duration;

#[allow(unsafe_code)]
mod ffi;

/// Short, fixed hardware setup/hold intervals use NuttX's board-calibrated
/// microsecond delay. Longer waits block the task in the scheduler.
pub struct Delay;

impl DelayNs for Delay {
    fn delay_ns(&mut self, ns: u32) {
        if ns == 0 {
            return;
        }
        if ns <= 10_000 {
            ffi::delay_us(ns.div_ceil(1_000));
        } else {
            std::thread::sleep(Duration::from_nanos(u64::from(ns)));
        }
    }
}
