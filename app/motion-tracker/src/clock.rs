use gnss::{aiding::TimeAid, PpsTime};
use logging::log;
use navigation::observations::{Measurement, Observation};
use std::time::{Duration, Instant, UNIX_EPOCH};
use os::clock::Control;

mod controller;

use controller::{Controller, InitialSeed, Policy, Source, State};

static INITIAL_SEED: InitialSeed = InitialSeed::new();
const POLICY: Policy = Policy {
    accuracy: Duration::from_millis(6),
    refresh_interval: Duration::from_secs(3),
    max_holdover: Duration::from_secs(5),
    max_slew_time: Duration::from_secs(50),
    clock_resolution: Duration::from_millis(1),
    drift_ppm: 100,
};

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
    let control = match os::clock::open() {
        Ok(control) => control,
        Err(os::clock::Error::Unsupported) => return None,
        Err(error) => {
            log::warn!("motion-tracker UTC clock unavailable: {error:?}");
            return None;
        }
    };
    control.capabilities().slew_rate_ppm?;
    match Controller::new_with_seed(control, POLICY, [Source { priority: 0 }], &INITIAL_SEED) {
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

    /// Reuse the admitted reference, never an unqualified wall-clock/RTC read.
    /// The original source expiry survives publication and busy submission.
    pub fn aiding_time(&mut self) -> Option<TimeAid> {
        let reference = self.0.aiding_reference().ok()??;
        let before = Instant::now();
        let now_us = gnss::monotonic_us();
        let after = Instant::now();
        aid_from_reference(reference, before, now_us, after)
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

    pub fn stop(&mut self) -> Result<(), os::clock::Error> {
        self.0.suspend()
    }
}

fn aid_from_reference(
    reference: controller::Observation,
    before: Instant,
    now_us: u64,
    after: Instant,
) -> Option<TimeAid> {
    let age = after.checked_duration_since(reference.at)?;
    if age >= POLICY.max_holdover {
        return None;
    }
    // Backdate with the bracket's end, rounded upward, plus the clock's
    // resolution. The reconstructed epoch must not extend source validity.
    let age = age.checked_add(POLICY.clock_resolution)?;
    let age_us = age
        .as_secs()
        .checked_mul(1_000_000)?
        .checked_add(u64::from(age.subsec_nanos().div_ceil(1_000)))?;
    let conversion = after
        .checked_duration_since(before)?
        .checked_add(POLICY.clock_resolution)?
        .checked_add(Duration::from_micros(2))?;
    let utc = reference.utc.duration_since(UNIX_EPOCH).ok()?;
    let aid = TimeAid {
        unix_time_ms: utc
            .as_secs()
            .checked_mul(1_000)?
            .checked_add(u64::from(utc.subsec_millis()))?
            .try_into()
            .ok()?,
        observed_at_us: now_us.checked_sub(age_us)?,
        uncertainty: reference.uncertainty.checked_add(conversion)?.checked_add(
            Duration::from_nanos(u64::from(utc.subsec_nanos() % 1_000_000)),
        )?,
        max_age: POLICY.max_holdover,
        // Controller drift is relative to real time. TimeAid applies ppm to
        // measured elapsed time; round up the slow-clock conversion.
        drift_ppm: (u64::from(POLICY.drift_ppm) * 1_000_000)
            .div_ceil(1_000_000 - u64::from(POLICY.drift_ppm))
            .try_into()
            .ok()?,
    };
    aid.at(now_us).ok()?;
    Some(aid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gnss::{Event, GnssFix, TimeReport};

    struct UnavailableControl;

    impl Control for UnavailableControl {
        fn capabilities(&self) -> os::clock::Capabilities {
            os::clock::Capabilities {
                slew_rate_ppm: None,
            }
        }

        fn set(&mut self, _: std::time::SystemTime) -> Result<(), os::clock::Error> {
            Err(os::clock::Error::Unsupported)
        }

        fn replace_adjustment(&mut self, _: i64) -> Result<i64, os::clock::Error> {
            Err(os::clock::Error::Unsupported)
        }

        fn pending_adjustment(&mut self) -> Result<i64, os::clock::Error> {
            Err(os::clock::Error::Unsupported)
        }
    }

    fn reference(at: Instant) -> controller::Observation {
        let clock = Controller::new(
            UnavailableControl,
            POLICY,
            [Source { priority: 0 }],
            controller::InitialTime::Preserve,
        )
        .unwrap();
        controller::Observation {
            source: 0,
            epoch: clock.epoch(),
            at,
            utc: UNIX_EPOCH + Duration::new(1_800_000_000, 1_234_567),
            uncertainty: Duration::from_micros(7),
        }
    }

    #[test]
    fn aiding_hint_encloses_clock_bracket_rounding_and_both_drift_directions() {
        let at = Instant::now();
        let sample = reference(at);
        let before = at + Duration::from_secs(1);
        let after = before + Duration::from_micros(250);
        let aid = aid_from_reference(sample, before, 10_000_000, after).unwrap();
        assert_eq!(aid.drift_ppm, 101);
        let source_utc = sample.utc.duration_since(UNIX_EPOCH).unwrap().as_nanos() as i128;
        // Independent elapsed-time endpoints: the native read can occur at
        // either bracket edge, and truncating its microseconds loses <1 us.
        for captured_ns in [1_000_000_000_i128, 1_000_250_000] {
            for discarded_ns in [0, 999] {
                let source_tick_ns = 10_000_000_000 + discarded_ns - captured_ns;
                for elapsed_us in [0_u64, 1_234_567, 3_900_000] {
                    let now_us = 10_000_000 + elapsed_us;
                    let (utc_ms, error) = aid.at(now_us).unwrap();
                    let lower = i128::from(utc_ms) * 1_000_000 - error.as_nanos() as i128;
                    let upper = i128::from(utc_ms) * 1_000_000 + error.as_nanos() as i128;
                    let measured = i128::from(now_us) * 1_000 - source_tick_ns;
                    for rate in [999_900, 1_000_100] {
                        let elapsed = measured * 1_000_000 / rate;
                        assert!(lower <= source_utc + elapsed - 7_000);
                        assert!(upper >= source_utc + elapsed + 7_000 + 1);
                    }
                }
            }
        }
    }

    #[test]
    fn repeated_aiding_publication_does_not_renew_the_source_lifetime() {
        let at = Instant::now();
        let sample = reference(at);
        let hint = |seconds, now_us| {
            let before = at + Duration::from_secs(seconds);
            aid_from_reference(sample, before, now_us, before + Duration::from_micros(250))
        };
        let first = hint(1, 10_000_000).unwrap();
        let later = hint(4, 13_000_000).unwrap();
        assert_eq!(first, later);
        assert_eq!(first.max_age, Duration::from_secs(5));
        assert!(first.at(14_000_000).is_err());
        assert!(hint(5, 14_000_000).is_none());
    }

    #[test]
    fn aiding_correlation_rejects_future_reversed_underflow_and_invalid_utc() {
        let at = Instant::now();
        let sample = reference(at);
        let before = at + Duration::from_secs(1);
        let after = before + Duration::from_micros(250);
        for (sample, before, ticks, after) in [
            (sample, before, 1, after),
            (sample, after, 10_000_000, before),
            (
                controller::Observation {
                    at: after + Duration::from_secs(1),
                    ..sample
                },
                before,
                10_000_000,
                after,
            ),
            (
                controller::Observation {
                    utc: UNIX_EPOCH - Duration::from_millis(1),
                    ..sample
                },
                before,
                10_000_000,
                after,
            ),
            (
                controller::Observation {
                    uncertainty: Duration::MAX,
                    ..sample
                },
                before,
                10_000_000,
                after,
            ),
        ] {
            assert!(aid_from_reference(sample, before, ticks, after).is_none());
        }
    }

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
            altitude_m: None,
            velocity_ned_mps: None,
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
