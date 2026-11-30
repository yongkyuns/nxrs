use gnss::PpsTime;
use navigation::observations::{Measurement, Observation};
use std::time::{Duration, Instant, UNIX_EPOCH};
use time::Control;

mod controller;

use controller::{Controller, InitialSeed, Policy, Source, State};

static INITIAL_SEED: InitialSeed = InitialSeed::new();

#[derive(Clone, Copy)]
pub(super) struct Sample {
    pulse: PpsTime,
    accuracy: Duration,
}

#[derive(Default)]
pub(super) struct GnssSource(Option<Sample>);

impl GnssSource {
    pub fn record(&mut self, event: &Observation) -> Option<Sample> {
        if let Some((report, _)) = event.gnss_time() {
            let accuracy = Duration::from_nanos(u64::from(report.time_accuracy_ns));
            self.0 = report
                .pps
                .filter(|_| accuracy <= Duration::from_millis(1))
                .map(|pulse| Sample { pulse, accuracy });
            return None;
        }

        let Some(Measurement::Gnss(fix)) = event.measurement() else {
            return None;
        };
        let sample = self.0.take()?;
        let utc_ms = sample.pulse.unix_seconds.checked_mul(1_000)?;
        // Require a usable fix from the same epoch. Retained or aided time
        // alone is insufficient evidence for setting the product clock.
        (fix.is_capture_time
            && fix.timestamp_us.abs_diff(sample.pulse.timestamp_us) <= 1_000
            && fix.receiver_utc_ms?.abs_diff(utc_ms) <= 1)
            .then_some(sample)
    }
}

pub(super) struct Clock<C>(Controller<C, 1>);

pub(super) fn open() -> Option<Clock<impl Control>> {
    let control = match time::open() {
        Ok(control) => control,
        Err(time::Error::Unsupported) => return None,
        Err(error) => {
            log::warn!("motion-tracker UTC clock unavailable: {error:?}");
            return None;
        }
    };
    control.capabilities().slew_rate_ppm?;
    let policy = Policy {
        accuracy: Duration::from_millis(6),
        refresh_interval: Duration::from_secs(3),
        max_holdover: Duration::from_secs(5),
        max_slew_time: Duration::from_secs(50),
        clock_resolution: Duration::from_millis(1),
        drift_ppm: 100,
    };
    match Controller::new_with_seed(control, policy, [Source { priority: 0 }], &INITIAL_SEED) {
        Ok(controller) => Some(Clock(controller)),
        Err(error) => {
            log::warn!("motion-tracker UTC clock unavailable: {error:?}");
            None
        }
    }
}

impl<C: Control> Clock<C> {
    pub fn deadline(&self) -> Option<Instant> {
        self.0.last_status().check_at
    }

    pub fn state(&self) -> State {
        self.0.last_status().state
    }

    pub fn poll_due(&mut self, now: Instant) {
        if self.deadline().is_some_and(|deadline| now >= deadline) {
            let _ = self.0.poll();
        }
    }

    pub fn observe(&mut self, sample: Sample) {
        let Ok(seconds) = u64::try_from(sample.pulse.unix_seconds) else {
            return;
        };
        let Some(utc) = UNIX_EPOCH.checked_add(Duration::from_secs(seconds)) else {
            return;
        };
        let Some((at, conversion)) = sample.pulse.local_instant() else {
            return;
        };
        if at.elapsed() > Duration::from_millis(400) || conversion > Duration::from_micros(200) {
            return;
        }
        // Receiver accuracy is an estimate. Budget additional error for the
        // electrical edge, task-independent capture and clock correlation.
        let uncertainty = sample.accuracy + conversion + Duration::from_millis(2);
        let _ = self.0.observe(controller::Observation {
            source: 0,
            epoch: self.0.epoch(),
            at,
            utc,
            uncertainty,
        });
    }

    pub fn stop(&mut self) -> Result<(), controller::Error> {
        self.0.suspend()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gnss::{Event, GnssFix, TimeReport};

    #[test]
    fn clock_sample_requires_accurate_pulse_and_a_matching_capture_fix() {
        let pulse = PpsTime {
            unix_seconds: 1_800_000_000,
            timestamp_us: 8_000_000,
        };
        let report = TimeReport {
            unix_seconds: pulse.unix_seconds - 1,
            nanoseconds: 999_999_900,
            time_accuracy_ns: 100,
            pps: Some(pulse),
        };
        let fix = GnssFix {
            sequence: 1,
            timestamp_us: pulse.timestamp_us - 1_000,
            is_capture_time: true,
            receiver_utc_ms: Some(pulse.unix_seconds * 1_000 - 1),
            latitude_deg: 0.0,
            longitude_deg: 0.0,
            speed_mps: 0.0,
            course_rad: None,
            quality: None,
        };
        let now = Instant::now();
        let mut pending = GnssSource::default();
        for (report, fix) in [
            (
                report,
                GnssFix {
                    is_capture_time: false,
                    ..fix
                },
            ),
            (
                report,
                GnssFix {
                    timestamp_us: pulse.timestamp_us + 500_000,
                    ..fix
                },
            ),
            (
                report,
                GnssFix {
                    receiver_utc_ms: Some(0),
                    ..fix
                },
            ),
            (
                TimeReport {
                    time_accuracy_ns: 1_000_001,
                    ..report
                },
                fix,
            ),
            (
                TimeReport {
                    pps: None,
                    ..report
                },
                fix,
            ),
        ] {
            assert!(pending
                .record(&Observation::gnss(Event::Time(report), now))
                .is_none());
            assert!(pending
                .record(&Observation::gnss(Event::Fix(fix), now))
                .is_none());
        }
        let fix = Observation::gnss(Event::Fix(fix), now);
        assert!(pending
            .record(&Observation::gnss(Event::Time(report), now))
            .is_none());
        assert_eq!(pending.record(&fix).unwrap().pulse, pulse);
        assert!(pending.record(&fix).is_none());
    }
}
