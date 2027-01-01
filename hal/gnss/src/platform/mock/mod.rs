//! Deterministic synthetic GNSS for architecture demonstrations.
#![forbid(unsafe_code)]
pub use crate::fixtures::devices;
#[cfg(feature = "playback")]
pub use crate::playback::construction as playback;

use crate::session;
use crate::{DeviceError, Event, GnssFix, Session};
use acquisition::mock::Timer;
use std::sync::atomic::{AtomicBool, Ordering};

static IN_USE: AtomicBool = AtomicBool::new(false);

struct Lease;
impl Drop for Lease {
    fn drop(&mut self) {
        IN_USE.store(false, Ordering::Release);
    }
}

#[derive(Default)]
struct SyntheticGnss {
    sequence: u64,
    north_m: f32,
    east_m: f32,
}

impl SyntheticGnss {
    fn fix(&mut self, now_us: u64) -> Result<GnssFix, DeviceError> {
        self.sequence = self.sequence.saturating_add(1);
        self.north_m += 0.05;
        self.east_m += 0.80;
        Ok(GnssFix {
            sequence: self.sequence,
            timestamp_us: now_us,
            is_capture_time: false,
            receiver_utc_ms: None,
            latitude_deg: f64::from(self.north_m) / 111_319.490_793,
            longitude_deg: f64::from(self.east_m) / 111_319.490_793,
            altitude_m: None,
            velocity_ned_mps: None,
            speed_mps: 4.0,
            course_rad: Some(0.08),
            quality: None,
        })
    }
}

/// Acquire the configured mock GNSS source with a task-context sink.
pub fn open<S: FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static>(
    sink: S,
) -> Result<impl Session + Send + 'static, DeviceError> {
    IN_USE
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .map_err(|_| DeviceError::Busy)?;
    let lease = Lease;
    let mut model = SyntheticGnss::default();
    let timer = Timer::default();
    session::start(16_384, timer.clone(), (sink, lease), move |stop, emit| {
        timer
            .run(stop, std::time::Duration::from_millis(200), |now| {
                emit(Event::Fix(model.fix(now).expect("synthetic sample")))
            })
            .map_err(|_| DeviceError::Io)
    })
    .map_err(|_| DeviceError::Io)
}
