//! Optional task-context IMU diagnostics.
use crate::DeviceError;

/// One die-temperature register observation on the shared monotonic clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TemperatureReading {
    pub timestamp_us: u64,
    pub temperature_c: Result<f32, DeviceError>,
}

#[cfg(any(test, platform = "nuttx"))]
pub(crate) fn temperature_sampler<S: peripheral::imu::Imu>(
    mut sink: impl FnMut(TemperatureReading),
) -> impl FnMut(&mut S) {
    let mut next_us = None;
    move |sensor| {
        let start = acquisition::monotonic_us();
        if start < *next_us.get_or_insert(start + 1_000_000) {
            return;
        }
        // Skip missed intervals instead of issuing a burst of diagnostic reads.
        next_us = Some(start + 1_000_000);
        let temperature_c = sensor.temperature_c().map_err(Into::into);
        sink(TemperatureReading {
            timestamp_us: start.midpoint(acquisition::monotonic_us()),
            temperature_c,
        });
    }
}
