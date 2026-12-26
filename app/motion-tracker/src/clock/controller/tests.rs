use super::*;
use std::time::UNIX_EPOCH;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Call {
    Set(SystemTime),
    Replace(i64),
    Query,
}

struct Fake {
    rate: Option<u32>,
    pending: i64,
    calls: Vec<Call>,
    fail: bool,
}

impl Fake {
    fn new(rate: Option<u32>) -> Self {
        Self {
            rate,
            pending: 0,
            calls: Vec::new(),
            fail: false,
        }
    }

    fn record(&mut self, call: Call) -> Result<(), os::clock::Error> {
        self.calls.push(call);
        if self.fail {
            Err(os::clock::Error::Io)
        } else {
            Ok(())
        }
    }
}

impl Control for Fake {
    fn capabilities(&self) -> os::clock::Capabilities {
        os::clock::Capabilities {
            slew_rate_ppm: self.rate,
        }
    }

    fn set(&mut self, utc: SystemTime) -> Result<(), os::clock::Error> {
        self.record(Call::Set(utc))?;
        self.pending = 0;
        Ok(())
    }

    fn replace_adjustment(&mut self, us: i64) -> Result<i64, os::clock::Error> {
        self.record(Call::Replace(us))?;
        Ok(std::mem::replace(&mut self.pending, us))
    }

    fn pending_adjustment(&mut self) -> Result<i64, os::clock::Error> {
        self.record(Call::Query)?;
        Ok(self.pending)
    }
}

impl Control for &mut Fake {
    fn capabilities(&self) -> os::clock::Capabilities {
        (**self).capabilities()
    }
    fn set(&mut self, utc: SystemTime) -> Result<(), os::clock::Error> {
        (**self).set(utc)
    }
    fn replace_adjustment(&mut self, us: i64) -> Result<i64, os::clock::Error> {
        (**self).replace_adjustment(us)
    }
    fn pending_adjustment(&mut self) -> Result<i64, os::clock::Error> {
        (**self).pending_adjustment()
    }
}

fn policy() -> Policy {
    Policy {
        accuracy: Duration::from_millis(1),
        refresh_interval: Duration::from_secs(10),
        max_holdover: Duration::from_secs(60),
        max_slew_time: Duration::from_secs(60),
        clock_resolution: Duration::from_micros(1),
        drift_ppm: 10,
    }
}

type TestController = Controller<Fake, 3>;

fn controller(initial: InitialTime) -> TestController {
    let mut controller = Controller::new(
        Fake::new(Some(500)),
        policy(),
        [
            Source { priority: 0 },
            Source { priority: 1 },
            Source { priority: 0 },
        ],
        initial,
    )
    .unwrap();
    assert_eq!(controller.control.calls, [Call::Replace(0)]);
    controller.control.calls.clear();
    controller
}

fn utc() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn observation(c: &TestController, source: usize, at: Instant, utc: SystemTime) -> Observation {
    Observation {
        source,
        epoch: c.epoch(),
        at,
        utc,
        uncertainty: Duration::from_micros(10),
    }
}

fn reading(at: Instant, utc: SystemTime) -> Reading {
    Reading {
        at,
        utc,
        uncertainty: Duration::from_micros(2),
    }
}

fn feed(c: &mut TestController, observation: Observation, read: Reading) -> Result<Status, Error> {
    c.admit(observation, read.at)?;
    check(c, read)
}

fn check(c: &mut TestController, read: Reading) -> Result<Status, Error> {
    let pending = c.pending()?;
    c.reconcile(read, pending)
}

#[test]
fn aiding_reference_requires_readback_and_keeps_original_source_epoch() {
    let mut c = controller(InitialTime::Unknown);
    c.policy.refresh_interval = Duration::from_secs(3);
    c.policy.max_holdover = Duration::from_secs(5);
    let at = c.minimum_at;
    let sample = observation(&c, 0, at, utc());
    assert!(c.qualified_reference().is_none());
    feed(&mut c, sample, reading(at, UNIX_EPOCH)).unwrap();
    assert!(c.qualified_reference().is_none());
    for elapsed in [
        Duration::ZERO,
        Duration::from_secs(3),
        Duration::from_secs(4),
    ] {
        check(&mut c, reading(at + elapsed, utc() + elapsed)).unwrap();
        let reference = c.qualified_reference().unwrap();
        assert_eq!(reference.at, sample.at);
        assert_eq!(reference.utc, sample.utc);
        assert_eq!(reference.uncertainty, sample.uncertainty);
        assert_eq!(reference.epoch, sample.epoch);
    }
    check(
        &mut c,
        reading(at + Duration::from_secs(5), utc() + Duration::from_secs(5)),
    )
    .unwrap();
    assert!(c.qualified_reference().is_none());
}

#[test]
fn aiding_reference_rechecks_backend_and_never_uses_old_synchronized_status() {
    let mut c = controller(InitialTime::Preserve);
    let at = c.minimum_at;
    let sample = observation(&c, 0, at, utc());
    feed(&mut c, sample, reading(at, utc())).unwrap();
    assert!(c.qualified_reference().is_some());
    c.control.fail = true;
    assert_eq!(
        c.aiding_reference().unwrap_err(),
        Error::Backend(os::clock::Error::Io)
    );
    assert_eq!(c.last_status().state, State::Fault);
    assert!(c.qualified_reference().is_none());
}

#[test]
fn aiding_reference_is_unavailable_during_correction_conflict_or_new_lifetime() {
    let mut c = controller(InitialTime::Preserve);
    let at = c.minimum_at;
    let sample = observation(&c, 0, at, utc());
    feed(
        &mut c,
        sample,
        reading(at, utc() - Duration::from_millis(5)),
    )
    .unwrap();
    assert_eq!(c.last_status().state, State::Adjusting);
    assert!(c.qualified_reference().is_none());
    assert!(check(&mut c, reading(at, utc() - Duration::from_secs(1))).is_err());
    assert_eq!(c.last_status().state, State::StepRequired);
    assert!(c.qualified_reference().is_none());
    let conflicting = observation(&c, 2, at, utc() + Duration::from_secs(1));
    assert_eq!(
        feed(&mut c, conflicting, reading(at, utc())).unwrap_err(),
        Error::Conflict
    );
    assert!(c.qualified_reference().is_none());
    c.suspend().unwrap();
    assert_eq!(c.aiding_reference().unwrap_err(), Error::Suspended);
    c.resume().unwrap();
    assert!(c.aiding_reference().unwrap().is_none());
    assert_eq!(c.observe(sample).unwrap_err(), Error::WrongEpoch);

    static SEED: InitialSeed = InitialSeed::new();
    assert!(SEED.claim());
    let mut restarted = Controller::new_with_seed(
        Fake::new(Some(500)),
        policy(),
        [Source { priority: 0 }],
        &SEED,
    )
    .unwrap();
    assert!(restarted.aiding_reference().unwrap().is_none());
}

#[test]
fn seed_is_once_and_requires_an_independent_readback() {
    let mut c = controller(InitialTime::Unknown);
    let at = c.minimum_at;
    let sample = observation(&c, 0, at, utc());
    let seeded = feed(&mut c, sample, reading(at, UNIX_EPOCH)).unwrap();
    assert_eq!(seeded.state, State::Checking);
    assert!(seeded.initialized);
    assert_eq!(seeded.error_bound, None);
    assert_eq!(c.control.calls, [Call::Query, Call::Set(utc())]);
    assert_eq!(
        check(&mut c, reading(at, utc())).unwrap().state,
        State::Synchronized
    );

    // Loss of freshness or all source evidence never grants another seed step.
    let later = at + Duration::from_secs(61);
    assert_eq!(
        check(&mut c, reading(later, utc())).unwrap().state,
        State::Holdover
    );
    assert!(c.last_status().initialized);
    let next = observation(&c, 0, later, utc() + Duration::from_secs(61));
    assert_eq!(
        feed(&mut c, next, reading(later, utc())).unwrap_err(),
        Error::StepRequired {
            offset_us: 61_000_000
        }
    );
    assert_eq!(
        c.control
            .calls
            .iter()
            .filter(|call| matches!(call, Call::Set(_)))
            .count(),
        1
    );
}

#[test]
fn ambiguous_seed_failure_cannot_be_retried_after_controller_restart() {
    static SEED: InitialSeed = InitialSeed::new();
    let open = || {
        Controller::new_with_seed(
            Fake::new(None),
            policy(),
            [Source { priority: 0 }; 3],
            &SEED,
        )
        .unwrap()
    };
    drop(open());
    let mut first = open();
    let at = first.minimum_at;
    let sample = observation(&first, 0, at, utc());
    first.control.fail = true;
    assert_eq!(
        feed(&mut first, sample, reading(at, UNIX_EPOCH)).unwrap_err(),
        Error::Backend(os::clock::Error::Io)
    );
    assert_eq!(first.control.calls, [Call::Set(utc())]);
    drop(first);

    let mut next = open();
    let at = next.minimum_at;
    let sample = observation(&next, 0, at, utc());
    assert!(matches!(
        feed(&mut next, sample, reading(at, UNIX_EPOCH)),
        Err(Error::StepRequired { .. })
    ));
    assert!(next.control.calls.is_empty());
    assert_eq!(
        check(&mut next, reading(at, utc())).unwrap().state,
        State::Synchronized
    );
}

#[test]
fn delayed_uncertain_initial_sample_preserves_the_one_seed() {
    let mut c = controller(InitialTime::Unknown);
    c.policy.drift_ppm = 1_000;
    let at = c.minimum_at;
    let delayed = at + Duration::from_secs(2);
    let sample = observation(&c, 0, at, utc());
    let status = feed(&mut c, sample, reading(delayed, UNIX_EPOCH)).unwrap();
    assert_eq!(status.state, State::Unknown);
    assert!(!status.initialized);
    assert!(c.seed_allowed);
    assert!(!c
        .control
        .calls
        .iter()
        .any(|call| matches!(call, Call::Set(_))));
    let fresh = observation(&c, 0, delayed, utc() + Duration::from_secs(2));
    assert_eq!(
        feed(&mut c, fresh, reading(delayed, UNIX_EPOCH))
            .unwrap()
            .state,
        State::Checking
    );
    assert_eq!(c.control.calls.last(), Some(&Call::Set(fresh.utc)));
}

#[test]
fn resume_before_first_synchronization_is_still_unknown() {
    let mut c = controller(InitialTime::Unknown);
    c.suspend().unwrap();
    c.resume().unwrap();
    assert_eq!(c.last_status().state, State::Unknown);
    assert!(!c.last_status().initialized);
    assert!(c.seed_allowed);
}

#[test]
fn input_rejection_does_not_mutate_the_clock_or_replace_evidence() {
    let mut c = controller(InitialTime::Preserve);
    let at = c.minimum_at + Duration::from_secs(2);
    let good = observation(&c, 0, at, utc());
    feed(&mut c, good, reading(at, utc())).unwrap();
    c.control.calls.clear();
    let cases = [
        (Observation { source: 3, ..good }, at, Error::InvalidSource),
        (
            Observation {
                epoch: Epoch(9),
                ..good
            },
            at,
            Error::WrongEpoch,
        ),
        (
            Observation {
                at: at + Duration::from_secs(1),
                ..good
            },
            at,
            Error::Future,
        ),
        (good, at + Duration::from_secs(61), Error::Stale),
        (good, at, Error::Reordered),
        (
            Observation {
                at: at - Duration::from_secs(1),
                ..good
            },
            at,
            Error::Reordered,
        ),
        (
            Observation {
                at: at + Duration::from_secs(1),
                uncertainty: Duration::from_secs(1),
                ..good
            },
            at + Duration::from_secs(1),
            Error::Uncertain,
        ),
        (
            Observation {
                at: c.minimum_at - Duration::from_nanos(1),
                ..good
            },
            at,
            Error::WrongEpoch,
        ),
    ];
    for (sample, now, expected) in cases {
        assert_eq!(c.admit(sample, now), Err(expected));
    }
    assert!(c.control.calls.is_empty());
    assert_eq!(c.observations[0].unwrap().at, good.at);
}

#[test]
fn replacement_uses_actual_error_without_double_counting_pending() {
    for sign in [1_i64, -1] {
        let mut c = controller(InitialTime::Preserve);
        let at = c.minimum_at;
        let shift = |base: SystemTime, us: u64| {
            if sign > 0 {
                base + Duration::from_micros(us)
            } else {
                base - Duration::from_micros(us)
            }
        };
        let first = observation(&c, 0, at, shift(utc(), 8_000));
        assert_eq!(
            feed(&mut c, first, reading(at, utc())).unwrap().state,
            State::Adjusting
        );
        assert_eq!(c.control.pending, sign * 8_000);
        // 3ms applied. New evidence measures 6ms, with 5ms still pending.
        c.control.pending = sign * 5_000;
        let next_at = at + Duration::from_secs(1);
        let wall = shift(utc() + Duration::from_secs(1), 3_000);
        let next = observation(&c, 0, next_at, shift(wall, 6_000));
        feed(&mut c, next, reading(next_at, wall)).unwrap();
        assert_eq!(c.control.calls.last(), Some(&Call::Replace(sign * 6_000)));
        assert_eq!(c.control.pending, sign * 6_000);
    }
}

#[test]
fn matching_residual_is_not_restarted_and_zero_is_not_proof_of_alignment() {
    let mut c = controller(InitialTime::Preserve);
    let at = c.minimum_at;
    let sample = observation(&c, 0, at, utc() + Duration::from_millis(5));
    feed(&mut c, sample, reading(at, utc())).unwrap();
    c.control.calls.clear();
    let status = check(&mut c, reading(at, utc())).unwrap();
    assert_eq!(status.state, State::Adjusting);
    assert_eq!(c.control.calls, [Call::Query]);
    c.control.pending = 0;
    assert_eq!(
        check(&mut c, reading(at, utc())).unwrap().state,
        State::Adjusting
    );
    assert_eq!(c.control.calls.last(), Some(&Call::Replace(5_000)));
    c.control.pending = 0;
    assert_eq!(
        check(&mut c, reading(at, sample.utc)).unwrap().state,
        State::Synchronized
    );
}

#[test]
fn entering_deadband_cancels_remaining_correction_before_alignment() {
    let mut c = controller(InitialTime::Preserve);
    let at = c.minimum_at;
    let sample = observation(&c, 0, at, utc());
    c.control.pending = -5_000;
    let status = feed(&mut c, sample, reading(at, utc())).unwrap();
    assert_eq!(c.control.calls.last(), Some(&Call::Replace(0)));
    assert_eq!(status.state, State::Checking);
    assert_eq!(status.error_bound, None);
    assert_eq!(
        check(&mut c, reading(at, utc())).unwrap().state,
        State::Synchronized
    );
}

#[test]
fn signed_large_surprises_stop_slew_without_stepping() {
    for negative in [false, true] {
        let mut c = controller(InitialTime::Preserve);
        let at = c.minimum_at;
        c.control.pending = 5_000;
        let target = if negative {
            utc() - Duration::from_secs(5)
        } else {
            utc() + Duration::from_secs(5)
        };
        let sample = observation(&c, 0, at, target);
        assert_eq!(
            feed(&mut c, sample, reading(at, utc())).unwrap_err(),
            Error::StepRequired {
                offset_us: if negative { -5_000_000 } else { 5_000_000 }
            }
        );
        assert_eq!(c.last_status().state, State::StepRequired);
        assert!(c.last_status().initialized);
        assert_eq!(c.control.pending, 0);
        assert!(!c
            .control
            .calls
            .iter()
            .any(|call| matches!(call, Call::Set(_))));
    }
}

#[test]
fn uncertainty_ages_and_historical_status_cannot_claim_current_quality() {
    let mut c = controller(InitialTime::Preserve);
    let at = c.minimum_at;
    let sample = observation(&c, 0, at, utc());
    let initial = feed(&mut c, sample, reading(at, utc())).unwrap();
    assert_eq!(initial.error_bound, Some(Duration::from_micros(13)));
    assert_eq!(initial.refresh_at, at + Duration::from_secs(10));
    assert_eq!(c.last_status().checked_at, at);
    let later = at + Duration::from_secs(10);
    let held = check(&mut c, reading(later, utc() + Duration::from_secs(10))).unwrap();
    assert_eq!(held.state, State::Holdover);
    assert_eq!(held.error_bound, Some(Duration::from_nanos(113_002)));
    assert_eq!(held.reference_age, Some(Duration::from_secs(10)));
    let expired = at + Duration::from_secs(61);
    c.control.pending = 100;
    let status = check(&mut c, reading(expired, utc() + Duration::from_secs(61))).unwrap();
    assert_eq!(status.state, State::Holdover);
    assert_eq!(status.error_bound, None);
    assert_eq!(c.control.pending, 0);
}

#[test]
fn active_slew_is_rechecked_at_reference_expiry() {
    let mut c = controller(InitialTime::Preserve);
    let start = c.minimum_at;
    let sample = observation(&c, 0, start, utc());
    let age = Duration::from_secs(59);
    let wall = utc() + age - Duration::from_millis(10);
    let status = feed(&mut c, sample, reading(start + age, wall)).unwrap();
    let expires = start + c.policy.max_holdover;
    assert_eq!(status.state, State::Adjusting);
    assert_eq!(status.check_at, Some(expires));

    let expired_read = Reading {
        uncertainty: Duration::from_secs(1),
        ..reading(expires, wall + Duration::from_secs(1))
    };
    let held = check(&mut c, expired_read).unwrap();
    assert_eq!(held.state, State::Holdover);
    assert_eq!(held.check_at, None);
    assert_eq!(c.control.pending, 0);
}

#[test]
fn drift_can_request_renewal_before_the_periodic_deadline() {
    let mut c = controller(InitialTime::Preserve);
    c.policy.drift_ppm = 1_000;
    let at = c.minimum_at;
    let sample = observation(&c, 0, at, utc());
    let status = feed(&mut c, sample, reading(at, utc())).unwrap();
    assert_eq!(status.refresh_at, at + Duration::from_micros(987_012));
}

#[test]
fn due_source_refresh_does_not_rearm_an_expired_clock_check() {
    let mut c = controller(InitialTime::Preserve);
    c.policy.drift_ppm = 500_000;
    let start = c.minimum_at;
    c.admit(observation(&c, 0, start, utc()), start).unwrap();
    let age = Duration::from_micros(988);
    let sample = Reading {
        uncertainty: c.policy.clock_resolution,
        ..reading(start + age, utc() + age)
    };
    let status = check(&mut c, sample).unwrap();
    assert_eq!(status.state, State::Synchronized);
    assert_eq!(status.refresh_at, status.checked_at);
    assert_eq!(status.check_at, None);
}

#[test]
fn priority_and_freshness_are_explicit_and_equal_priority_conflict_stops_correction() {
    let mut c = controller(InitialTime::Preserve);
    let at = c.minimum_at;
    let preferred = observation(&c, 0, at, utc() + Duration::from_millis(5));
    feed(&mut c, preferred, reading(at, utc())).unwrap();
    let fallback = observation(&c, 1, at, utc() + Duration::from_secs(1));
    assert_eq!(
        feed(&mut c, fallback, reading(at, utc())).unwrap().source,
        Some(0)
    );
    let conflicting = observation(&c, 2, at, utc() - Duration::from_millis(5));
    assert_eq!(
        feed(&mut c, conflicting, reading(at, utc())).unwrap_err(),
        Error::Conflict
    );
    assert_eq!(c.last_status().state, State::Conflict);
    assert_eq!(c.control.pending, 0);
    // A fresh fallback wins over old preferred sources; old disagreement does
    // not permanently prevent recovery from a genuinely new observation.
    let later = at + Duration::from_secs(11);
    let fallback = observation(&c, 1, later, utc() + Duration::from_secs(11));
    let status = feed(&mut c, fallback, reading(later, fallback.utc)).unwrap();
    assert_eq!(status.source, Some(1));
    assert_eq!(status.state, State::Synchronized);
}

#[test]
fn three_sources_must_share_a_common_possible_utc() {
    let mut c = controller(InitialTime::Preserve);
    c.sources.fill(Source { priority: 0 });
    let at = c.minimum_at;
    // Each wide interval overlaps the best narrow interval, but they do not
    // overlap each other. Comparing only against the best misses this conflict.
    let intervals = [
        (utc(), Duration::from_micros(1)),
        (
            utc() - Duration::from_micros(4),
            Duration::from_nanos(4_500),
        ),
        (
            utc() + Duration::from_micros(4),
            Duration::from_nanos(2_500),
        ),
    ];
    for (source, (utc, uncertainty)) in intervals.into_iter().enumerate() {
        c.admit(
            Observation {
                uncertainty,
                ..observation(&c, source, at, utc)
            },
            at,
        )
        .unwrap();
    }
    assert_eq!(
        check(&mut c, reading(at, utc())).unwrap_err(),
        Error::Conflict
    );
    assert_eq!(c.last_status().state, State::Conflict);
}

#[test]
fn expired_source_overflow_cannot_poison_a_fresh_fallback() {
    let mut c = controller(InitialTime::Preserve);
    let at = c.minimum_at;
    // This witness requires a SystemTime near the signed-seconds limit.
    // Other targets may have a narrower or wider representable range.
    let Some(far_utc) = UNIX_EPOCH.checked_add(Duration::from_secs(i64::MAX as u64 - 10)) else {
        return;
    };
    if far_utc.checked_add(Duration::from_secs(61)).is_some() {
        return;
    }
    c.admit(observation(&c, 0, at, far_utc), at).unwrap();
    let later = at + Duration::from_secs(61);
    let fresh = observation(&c, 1, later, utc());
    let status = feed(&mut c, fresh, reading(later, utc())).unwrap();
    assert_eq!(status.source, Some(1));
    assert_eq!(status.state, State::Synchronized);
}

#[test]
fn backend_failures_do_not_claim_the_requested_change_or_restore_seed_permission() {
    let mut c = controller(InitialTime::Unknown);
    let at = c.minimum_at;
    let sample = observation(&c, 0, at, utc());
    c.admit(sample, at).unwrap();
    c.control.fail = true;
    assert_eq!(
        c.reconcile(reading(at, UNIX_EPOCH), 0).unwrap_err(),
        Error::Backend(os::clock::Error::Io)
    );
    assert_eq!(c.last_status().state, State::Fault);
    assert!(!c.last_status().initialized);
    assert!(!c.seed_allowed);
    c.control.fail = false;
    assert!(matches!(
        check(&mut c, reading(at, UNIX_EPOCH)),
        Err(Error::StepRequired { .. })
    ));
    assert_eq!(
        c.control
            .calls
            .iter()
            .filter(|call| matches!(call, Call::Set(_)))
            .count(),
        1
    );

    for pending in [0, 5_000] {
        let mut c = controller(InitialTime::Preserve);
        let at = c.minimum_at;
        let target = if pending == 0 {
            utc() + Duration::from_millis(5)
        } else {
            utc()
        };
        c.admit(observation(&c, 0, at, target), at).unwrap();
        c.control.fail = true;
        assert_eq!(
            c.reconcile(reading(at, utc()), pending).unwrap_err(),
            Error::Backend(os::clock::Error::Io)
        );
        assert_eq!(c.last_status().state, State::Fault);
        assert_eq!(c.last_status().pending_us, None);
        assert_eq!(c.last_status().error_bound, None);
        assert!(c.last_status().initialized);
    }
    let mut c = controller(InitialTime::Preserve);
    c.control.fail = true;
    assert_eq!(c.poll().unwrap_err(), Error::Backend(os::clock::Error::Io));
    assert_eq!(c.last_status().state, State::Fault);
}

#[test]
fn suspend_failure_invalidates_quality_and_resume_rejects_delayed_observations() {
    let mut c = controller(InitialTime::Preserve);
    let at = c.minimum_at;
    let old = observation(&c, 0, at, utc());
    feed(&mut c, old, reading(at, utc())).unwrap();
    assert_eq!(c.resume(), Err(Error::NotSuspended));
    c.control.fail = true;
    assert_eq!(c.suspend(), Err(os::clock::Error::Io));
    assert_eq!(c.last_status().state, State::Suspended);
    assert!(c.observations.iter().all(Option::is_none));
    assert_eq!(c.observe(old).unwrap_err(), Error::Suspended);
    assert_eq!(c.resume(), Err(Error::Backend(os::clock::Error::Io)));
    c.control.fail = false;
    let epoch = c.resume().unwrap();
    assert_ne!(old.epoch, epoch);
    assert!(c.last_status().initialized);
    assert_eq!(c.observe(old).unwrap_err(), Error::WrongEpoch);
    let relabeled = Observation { epoch, ..old };
    assert_eq!(c.observe(relabeled).unwrap_err(), Error::WrongEpoch);
    let at = c.minimum_at;
    let fresh = observation(&c, 0, at, utc() + Duration::from_secs(1));
    assert_eq!(
        feed(&mut c, fresh, reading(at, utc())).unwrap_err(),
        Error::StepRequired {
            offset_us: 1_000_000
        }
    );
}

#[test]
fn step_only_provider_can_seed_but_never_substitutes_steps_for_slewing() {
    let mut c = Controller::new(
        Fake::new(None),
        policy(),
        [Source { priority: 0 }; 3],
        InitialTime::Unknown,
    )
    .unwrap();
    assert!(c.control.calls.is_empty());
    let at = c.minimum_at;
    let sample = observation(&c, 0, at, utc());
    feed(&mut c, sample, reading(at, UNIX_EPOCH)).unwrap();
    assert_eq!(c.control.calls, [Call::Set(utc())]);
    assert_eq!(
        check(&mut c, reading(at, utc())).unwrap().state,
        State::Synchronized
    );
    assert_eq!(
        check(&mut c, reading(at, utc() - Duration::from_millis(5))).unwrap_err(),
        Error::StepRequired { offset_us: 5_000 }
    );
    c.suspend().unwrap();
    c.resume().unwrap();
    assert_eq!(c.control.calls, [Call::Set(utc())]);
}

#[test]
fn invalid_policy_arithmetic_and_excessive_read_brackets_fail_conservatively() {
    assert!(matches!(
        Controller::new(Fake::new(Some(500)), policy(), [], InitialTime::Unknown),
        Err(Error::InvalidPolicy)
    ));
    for policy in [
        Policy {
            accuracy: Duration::ZERO,
            ..policy()
        },
        Policy {
            refresh_interval: Duration::ZERO,
            ..policy()
        },
        Policy {
            max_holdover: Duration::from_secs(1),
            ..policy()
        },
        Policy {
            clock_resolution: Duration::from_millis(1),
            ..policy()
        },
        Policy {
            drift_ppm: 1_000_001,
            ..policy()
        },
        Policy {
            max_slew_time: Duration::MAX,
            ..policy()
        },
    ] {
        assert!(matches!(
            Controller::new(
                Fake::new(Some(500)),
                policy,
                [Source { priority: 0 }],
                InitialTime::Unknown
            ),
            Err(Error::InvalidPolicy)
        ));
    }
    assert!(matches!(
        Controller::new(
            Fake::new(Some(0)),
            policy(),
            [Source { priority: 0 }],
            InitialTime::Unknown
        ),
        Err(Error::InvalidPolicy)
    ));
    assert_eq!(
        scale(Duration::MAX, 1_000_000, 1, true),
        Err(Error::OutOfRange)
    );
    assert_eq!(
        scale(Duration::from_nanos(1), 1, 1_000_000, true),
        Ok(Duration::from_nanos(1))
    );
    let mut c = controller(InitialTime::Preserve);
    let at = c.minimum_at;
    c.admit(observation(&c, 0, at, utc()), at).unwrap();
    c.control.pending = 100;
    assert_eq!(
        c.reconcile(
            Reading {
                uncertainty: Duration::from_secs(1),
                ..reading(at, utc())
            },
            100
        )
        .unwrap_err(),
        Error::Uncertain
    );
    assert_eq!(c.last_status().state, State::Fault);
    assert_eq!(c.control.calls, [Call::Replace(0)]);
    assert_eq!(c.control.pending, 0);
}

#[test]
fn invalid_constructor_horizon_cannot_cancel_an_existing_adjustment() {
    let mut control = Fake::new(Some(500));
    control.pending = 8_000;
    assert!(matches!(
        Controller::new(
            &mut control,
            Policy {
                max_slew_time: Duration::MAX,
                ..policy()
            },
            [Source { priority: 0 }],
            InitialTime::Preserve
        ),
        Err(Error::InvalidPolicy)
    ));
    assert!(control.calls.is_empty());
    assert_eq!(control.pending, 8_000);
}

#[test]
fn duration_ratios_match_exact_arithmetic_at_fraction_and_overflow_boundaries() {
    // Keep the wide arithmetic in this independent host oracle, not firmware.
    for (numerator, denominator) in [
        (0, 1),
        (1, 1),
        (1, 1_000_000),
        (1_000_000, 1),
        (10, 999_990),
        (999_990, 10),
        (500, 1_000_000),
        (1_000_000, 500),
        (999_999, 1_000_000),
        (1_000_000, 999_999),
        (1_000_000, 1_000_000),
        (u32::MAX, 1),
        (1, u32::MAX),
        (u32::MAX, u32::MAX),
    ] {
        for seconds in [
            0,
            1,
            u64::from(denominator) - 1,
            u64::from(denominator),
            u64::from(denominator) + 1,
            u64::MAX / u64::from(numerator.max(1)),
            u64::MAX - 1,
            u64::MAX,
        ] {
            for subsec in [0, 1, 499_999_999, 999_999_998, 999_999_999] {
                let value = Duration::new(seconds, subsec);
                let product = value.as_nanos() * u128::from(numerator);
                for round_up in [false, true] {
                    let nanos = if round_up {
                        product.div_ceil(u128::from(denominator))
                    } else {
                        product / u128::from(denominator)
                    };
                    let expected = if nanos <= Duration::MAX.as_nanos() {
                        Ok(Duration::new(
                            (nanos / 1_000_000_000) as u64,
                            (nanos % 1_000_000_000) as u32,
                        ))
                    } else {
                        Err(Error::OutOfRange)
                    };
                    assert_eq!(
                        scale(value, numerator, denominator, round_up),
                        expected,
                        "{value:?} * {numerator}/{denominator}, round_up={round_up}"
                    );
                }
            }
        }
    }
}

#[test]
fn signed_offset_preserves_microsecond_truncation_and_rejects_overflow() {
    for negative in [false, true] {
        for distance in [
            Duration::from_nanos(999),
            Duration::from_nanos(1_999),
            Duration::from_micros(i64::MAX as u64),
            Duration::from_micros(i64::MAX as u64) + Duration::from_nanos(999),
            Duration::from_micros(i64::MAX as u64 + 1),
        ] {
            let mut c = controller(InitialTime::Preserve);
            c.policy.accuracy = Duration::MAX;
            c.policy.drift_ppm = 0;
            let at = c.minimum_at;
            let target = if negative {
                utc().checked_sub(distance)
            } else {
                utc().checked_add(distance)
            };
            // SystemTime's range is target-specific; the Duration oracle above
            // exercises arithmetic limits even when this UTC cannot be formed.
            let Some(target) = target else { continue };
            let sample = observation(&c, 0, at, target);
            let result = feed(&mut c, sample, reading(at, utc()));
            if distance.as_micros() > i64::MAX as u128 {
                assert_eq!(result.unwrap_err(), Error::OutOfRange);
                assert_eq!(c.last_status().state, State::Fault);
            } else {
                let micros = distance.as_micros() as i64;
                assert_eq!(
                    result.unwrap().offset_us,
                    Some(if negative { -micros } else { micros })
                );
            }
            assert!(!c
                .control
                .calls
                .iter()
                .any(|call| matches!(call, Call::Set(_) | Call::Replace(_))));
        }
    }
}
