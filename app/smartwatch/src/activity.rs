//! Ordered health processing on the selected IMU's acquisition task.
use health_service::{Health, ACTIVITY_MAX_AGE_US};
use imu::{Device, DeviceError, Event, ImuSample};
use imu_service::{ImuHandle, ImuService};
use messaging::latest;
use std::time::{Duration, Instant};

pub(super) const RETIRE_RETRY: Duration = Duration::from_millis(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum View {
    Missing,
    Unavailable,
    Fault(DeviceError),
    Current { steps: u32, expires: Instant },
}

impl View {
    pub(super) fn steps(self, now: Instant) -> Option<u32> {
        match self {
            Self::Current { steps, expires } if now < expires => Some(steps),
            _ => None,
        }
    }

    fn expiry(self, now: Instant) -> Option<Instant> {
        match self {
            Self::Current { expires, .. } if now < expires => Some(expires),
            _ => None,
        }
    }
}

struct Processor {
    health: Health,
    publisher: latest::Publisher<View, 1>,
    previous: View,
}

impl Processor {
    fn record(
        &mut self,
        event: Event,
        now: Instant,
        capture: impl FnOnce(ImuSample) -> Option<(Instant, Duration)>,
    ) -> bool {
        if matches!(self.previous, View::Fault(_)) {
            return false;
        }
        let view = match event {
            Event::Sample(sample) => self
                .health
                .imu(sample)
                .value
                .ok()
                .and_then(|activity| {
                    let (captured, uncertainty) = capture(sample)?;
                    let expires = captured
                        .checked_sub(uncertainty)?
                        .checked_add(Duration::from_micros(ACTIVITY_MAX_AGE_US))?;
                    Some(View::Current {
                        steps: activity.observed_steps,
                        expires,
                    })
                })
                .unwrap_or(View::Unavailable),
            Event::Failed(error) => View::Fault(error),
            Event::Temperature(_) => return false,
        };
        // Publish freshness on each admitted sample. An unchanged visible
        // value needs no wake; the owner's existing expiry deadline observes it.
        let changed = self.previous.steps(now) != view.steps(now) || matches!(view, View::Fault(_));
        self.publisher.publish(view);
        self.previous = view;
        changed
    }
}

pub(super) enum Activity {
    Inactive(View),
    Running {
        handle: ImuHandle,
        reader: latest::Reader<View>,
    },
}

impl Activity {
    pub(super) fn start(
        device: &'static impl Device,
        mut wake: impl FnMut() + Send + 'static,
    ) -> Self {
        let config = match device.default_config() {
            Ok(config) => imu::Config {
                min_rate_millihz: 25_000,
                max_rate_millihz: 50_000,
                max_delivery_interval_us: 40_000,
                ..config
            },
            Err(DeviceError::Unsupported) => return Self::Inactive(View::Missing),
            Err(error) => return Self::Inactive(View::Fault(error)),
        };
        let (publisher, [reader]) = latest::channel(View::Unavailable);
        let mut processor = Processor {
            health: Health::default(),
            publisher,
            previous: View::Unavailable,
        };
        match ImuService::new()
            .with_config(config)
            .start_on(device, move |event| {
                if processor.record(event.value, event.at, ImuSample::local_instant) {
                    wake();
                }
                // Latest-value delivery never rejects an ordered source sample.
                Ok(())
            }) {
            Ok(handle) => Self::Running { handle, reader },
            Err(error) => Self::Inactive(View::Fault(error)),
        }
    }

    pub(super) fn reading(&mut self, now: Instant) -> (View, Option<Instant>) {
        let (handle, reader) = match self {
            Self::Inactive(view) => return (*view, None),
            Self::Running { handle, reader } => (handle, reader),
        };
        if let Some(error) = handle.reap() {
            *self = Self::Inactive(View::Fault(error));
            return (View::Fault(error), None);
        }
        let view = reader.read();
        if let View::Fault(error) = view {
            // The terminal callback has run; consume the joined result while
            // retaining ownership if native cancellation is still uncertain.
            let result = handle.join();
            if handle.is_quiescent() {
                let fault = View::Fault(result.err().unwrap_or(error));
                *self = Self::Inactive(fault);
                return (fault, None);
            }
            return (view, Some(now + RETIRE_RETRY));
        }
        (view, view.expiry(now))
    }

    pub(super) fn stop(&mut self) -> Result<(), DeviceError> {
        let Self::Running { handle, .. } = self else {
            return Ok(());
        };
        let result = handle.stop();
        if handle.is_quiescent() {
            *self = Self::Inactive(result.err().map_or(View::Missing, View::Fault));
        }
        result
    }

    pub(super) fn is_quiescent(&self) -> bool {
        matches!(self, Self::Inactive(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(sequence: u64, timestamp_us: u64, acceleration: f32) -> ImuSample {
        ImuSample {
            sequence,
            timestamp_us,
            is_capture_time: true,
            sample_interval_us: 40_000,
            accel_mps2: [0.0, 0.0, acceleration],
            gyro_rps: [0.0; 3],
        }
    }

    #[test]
    fn ordered_samples_publish_freshness_without_waking_for_each_sample() {
        let (publisher, [mut reader]) = latest::channel(View::Unavailable);
        let mut processor = Processor {
            health: Health::default(),
            publisher,
            previous: View::Unavailable,
        };
        let start = Instant::now();
        let mut wakes = 0;
        for n in 1..=10 {
            let now = start + Duration::from_millis(n * 40);
            wakes += usize::from(processor.record(
                Event::Sample(sample(n, n * 40_000, 9.81)),
                now,
                |_| Some((now, Duration::from_micros(5))),
            ));
            assert_eq!(reader.read().steps(now), Some(0));
        }
        assert_eq!(wakes, 1);
        let now = start + Duration::from_millis(440);
        assert!(
            processor.record(Event::Sample(sample(11, 440_000, 12.0)), now, |_| Some((
                now,
                Duration::from_micros(5)
            )))
        );
        let live = reader.read();
        assert_eq!(live.steps(now), Some(1));
        assert!(!processor.record(
            Event::Temperature(imu::TemperatureReading {
                sequence: 0,
                timestamp_us: 440_000,
                temperature_c: Ok(35.0),
            }),
            now,
            |_| unreachable!(),
        ));
        assert_eq!(reader.read(), live);
        let expiry = now + Duration::from_micros(ACTIVITY_MAX_AGE_US - 5);
        assert_eq!(live.expiry(now), Some(expiry));
        assert_eq!(live.steps(expiry), None);
        let now = now + Duration::from_millis(40);
        // A missing sequence invalidates the estimate without treating it as zero steps.
        assert!(
            processor.record(Event::Sample(sample(13, 480_000, 9.81)), now, |_| Some((
                now,
                Duration::ZERO
            )))
        );
        assert_eq!(reader.read().steps(now), None);
        let now = now + Duration::from_millis(40);
        assert!(
            processor.record(Event::Sample(sample(14, 520_000, 9.81)), now, |_| Some((
                now,
                Duration::ZERO
            )))
        );
        assert_eq!(reader.read().steps(now), Some(1));
        assert!(processor.record(Event::Failed(DeviceError::Io), now, |_| unreachable!()));
        assert_eq!(reader.read(), View::Fault(DeviceError::Io));
        assert!(
            !processor.record(Event::Sample(sample(15, 560_000, 9.81)), now, |_| Some((
                now,
                Duration::ZERO
            )))
        );
        assert_eq!(reader.read(), View::Fault(DeviceError::Io));
    }

    #[test]
    fn unavailable_or_unsupported_selected_imu_stays_inactive() {
        let device = device::imu();
        // The normal host has no selected device. The explicit mock profile
        // offers only 100Hz, which cannot meet the activity cadence.
        let expected = if device.default_config().is_ok() {
            View::Fault(DeviceError::Unsupported)
        } else {
            View::Missing
        };
        let mut activity =
            Activity::start(device, || panic!("an unsupported source woke the owner"));
        assert_eq!(activity.reading(Instant::now()), (expected, None));
        assert!(activity.is_quiescent());
    }
}
