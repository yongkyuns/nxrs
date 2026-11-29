//! Public clock controls must leave an already-running monotonic sleep intact.
use crate::target::{read, reference, CLOCK_RESOLUTION_NS, SCHEDULER_TICK_NS, SECOND, SEED};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use time::Control;

pub fn run() {
    let mut clock = time::open().unwrap();
    for (name, action, step) in [
        ("positive", 2_000_i64, false),
        ("negative", -2_000, false),
        ("forward", 3 * SECOND as i64, true),
        ("backward", -(3 * SECOND as i64), true),
    ] {
        clock.set(UNIX_EPOCH + Duration::from_secs(SEED)).unwrap();
        let requested_ns = if step { 250_000_000 } else { 1_250_000_000 };
        let origin = Instant::now();
        let (sender, receiver) = mpsc::sync_channel(0);
        let worker = thread::spawn(move || {
            let first = read(origin);
            sender.send(first).unwrap();
            thread::sleep(Duration::from_nanos(requested_ns));
            (first, read(origin))
        });
        let started = receiver.recv().unwrap();
        thread::sleep(Duration::from_millis(50));
        let before = reference();
        if step {
            let now = SystemTime::now();
            let amount = Duration::from_nanos(action.unsigned_abs());
            clock
                .set(if action < 0 {
                    now - amount
                } else {
                    now + amount
                })
                .unwrap();
        } else {
            assert_eq!(clock.replace_adjustment(action).unwrap(), 0);
        }
        let after = reference();
        let request_at = before + (after - before) / 2;
        let request_span_ns = after - before;
        let (first, last) = worker.join().unwrap();
        assert_eq!(first.reference, started.reference);
        assert!(first.reference < before && before <= after && after < last.reference);
        let reference_ns = last.reference - first.reference;
        let monotonic_ns = last.mono - first.mono;
        let wall_ns = last.wall - first.wall;
        let uncertainty_ns = 2 * CLOCK_RESOLUTION_NS + first.span + last.span;
        assert!(reference_ns + SCHEDULER_TICK_NS >= requested_ns);
        assert!(reference_ns <= requested_ns + requested_ns / 50 + uncertainty_ns);
        assert!((monotonic_ns as i64 - reference_ns as i64).unsigned_abs() <= uncertainty_ns);

        let query_before = reference();
        let pending_us = clock.pending_adjustment().unwrap();
        let query_after = reference();
        let pending_elapsed_ns = query_before + (query_after - query_before) / 2 - request_at;
        let pending_uncertainty_us = 1
            + (query_after - query_before + request_span_ns + 2 * CLOCK_RESOLUTION_NS)
                .div_ceil(2_000_000);
        if step {
            assert_eq!(pending_us, 0);
            assert!(
                (wall_ns - monotonic_ns as i64 - action).unsigned_abs()
                    <= uncertainty_ns + request_span_ns
            );
        } else {
            let applied =
                ((last.reference - request_at) / 2_000).min(action.unsigned_abs() * 1_000);
            let expected_pending = action.signum()
                * action
                    .unsigned_abs()
                    .saturating_sub(pending_elapsed_ns / 2_000_000) as i64;
            assert!((pending_us - expected_pending).unsigned_abs() <= pending_uncertainty_us);
            assert!(
                pending_us.signum() == action.signum() && pending_us.abs() < action.abs() - 500
            );
            assert!(uncertainty_ns + request_span_ns < applied);
            assert!(
                (wall_ns - monotonic_ns as i64 - action.signum() * applied as i64).unsigned_abs()
                    <= uncertainty_ns + request_span_ns
            );
        }
        println!("TIME_SYNC {{\"kind\":\"wait\",\"name\":\"{name}\",\"step\":{step},\"action\":{action},\"requested_ns\":{requested_ns},\"reference_ns\":{reference_ns},\"monotonic_ns\":{monotonic_ns},\"wall_ns\":{wall_ns},\"uncertainty_ns\":{uncertainty_ns},\"action_offset_ns\":{},\"action_completed_offset_ns\":{},\"request_offset_ns\":{},\"request_span_ns\":{request_span_ns},\"pending_elapsed_ns\":{pending_elapsed_ns},\"pending_uncertainty_us\":{pending_uncertainty_us},\"pending_us\":{pending_us}}}", before - first.reference, after - first.reference, request_at - first.reference);
        clock.cancel_adjustment().unwrap();
    }
}
