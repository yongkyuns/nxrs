//! Isolated ESP32-S3 public clock-control witness; never changes a host clock.
#[cfg(not(target_os = "nuttx"))]
fn main() {
    eprintln!("esp_time requires its isolated NuttX ESP32-S3 image");
    std::process::exit(2);
}

#[cfg(target_os = "nuttx")]
fn main() {
    target::run();
}

#[cfg(target_os = "nuttx")]
mod target {
    use std::sync::Barrier;
    use std::thread;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    use os::clock::{Control, Error};

    extern "C" {
        fn esp_time_reference_start() -> i32;
        fn esp_time_reference_ns() -> u64;
        fn esp_time_reference_stop();
    }

    const TICK_NS: u64 = 1_000_000;
    const REFERENCE_QUANTUM_NS: u64 = 1_000;
    const SECOND: u64 = 1_000_000_000;

    fn reference() -> u64 {
        let value = unsafe { esp_time_reference_ns() };
        assert!(value < 120 * SECOND, "reference lifetime exceeded");
        value
    }

    #[derive(Clone, Copy)]
    struct Read {
        wall: i64,
        mono: u64,
        reference: u64,
        span: u64,
    }

    fn read(origin: Instant) -> Read {
        let before = reference();
        let mono = Instant::now().checked_duration_since(origin).unwrap();
        let wall = i64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        )
        .unwrap();
        let after = reference();
        Read {
            wall,
            mono: u64::try_from(mono.as_nanos()).unwrap(),
            reference: before + (after - before) / 2,
            span: after - before,
        }
    }

    fn uncertainty(first: Read, last: Read) -> u64 {
        2 * TICK_NS + first.span + last.span + 2 * REFERENCE_QUANTUM_NS
    }

    fn phase(name: &str, request_us: i64) {
        let origin = Instant::now();
        let first = read(origin);
        let mut last = first;
        let (mut reads, mut mono_reversals, mut wall_reversals, mut jumps) =
            (0u64, 0u64, 0u64, 0u64);
        let (mut max_read_span_ns, mut max_pair_bound_ns) = (first.span, 0);
        loop {
            let next = read(origin);
            let elapsed = next.reference.checked_sub(last.reference).unwrap();
            mono_reversals += u64::from(next.mono < last.mono);
            wall_reversals += u64::from(next.wall < last.wall);
            let bound = uncertainty(last, next) + elapsed.div_ceil(2_000);
            let correction = (next.wall - last.wall) - (next.mono as i64 - last.mono as i64);
            jumps += u64::from(correction.unsigned_abs() > bound);
            reads += 1;
            max_read_span_ns = max_read_span_ns.max(next.span);
            max_pair_bound_ns = max_pair_bound_ns.max(bound);
            last = next;
            // Six seconds accumulates 3 ms at 500 ppm, exceeding the 2 ms
            // endpoint quantization budget; a no-op wall adjustment fails.
            if last.reference - first.reference >= 6 * SECOND {
                break;
            }
        }
        let reference_ns = last.reference - first.reference;
        let monotonic_ns = last.mono as i64 - first.mono as i64;
        let wall_ns = last.wall - first.wall;
        let uncertainty_ns = uncertainty(first, last);
        let first_read_span_ns = first.span;
        let last_read_span_ns = last.span;
        let expected = request_us.signum()
            * (request_us.unsigned_abs() * 1_000).min(reference_ns / 2_000) as i64;
        println!("ESP_TIME {{\"kind\":\"phase\",\"name\":\"{name}\",\"request_us\":{request_us},\"reference_ns\":{reference_ns},\"monotonic_ns\":{monotonic_ns},\"wall_ns\":{wall_ns},\"reads\":{reads},\"mono_reversals\":{mono_reversals},\"wall_reversals\":{wall_reversals},\"jumps\":{jumps},\"max_read_span_ns\":{max_read_span_ns},\"max_pair_bound_ns\":{max_pair_bound_ns},\"first_read_span_ns\":{first_read_span_ns},\"last_read_span_ns\":{last_read_span_ns},\"uncertainty_ns\":{uncertainty_ns}}}");
        assert!(reads > 100);
        assert_eq!((mono_reversals, wall_reversals, jumps), (0, 0, 0));
        assert!(
            max_pair_bound_ns < 5 * TICK_NS,
            "read uncertainty exceeds fixture limit"
        );
        assert!((monotonic_ns - reference_ns as i64).unsigned_abs() <= uncertainty_ns);
        assert!(request_us == 0 || expected.unsigned_abs() > uncertainty_ns);
        assert!((wall_ns - monotonic_ns - expected).unsigned_abs() <= uncertainty_ns);
    }

    fn signed_phase(clock: &mut impl Control, name: &str, request_us: i64) {
        let requested = reference();
        assert_eq!(clock.replace_adjustment(request_us).unwrap(), 0);
        let admitted = reference();
        phase(name, request_us);
        let before = reference();
        let pending_us = clock.pending_adjustment().unwrap();
        let after = reference();
        let elapsed_ns = before - admitted;
        let uncertainty_us =
            2 + (admitted - requested + after - before + TICK_NS).div_ceil(2_000_000);
        let expected = request_us.signum()
            * (request_us
                .unsigned_abs()
                .saturating_sub(elapsed_ns / 2_000_000)) as i64;
        assert_eq!(pending_us.signum(), request_us.signum());
        assert!((pending_us - expected).unsigned_abs() <= uncertainty_us);
        let cancel_start_ref_ns = reference();
        let cancelled_us = clock.cancel_adjustment().unwrap();
        let cancel_end_ref_ns = reference();
        let cancel_uncertainty_us = 2 + (cancel_end_ref_ns - before + TICK_NS).div_ceil(2_000_000);
        assert_eq!(cancelled_us.signum(), request_us.signum());
        assert!(cancelled_us.unsigned_abs() <= pending_us.unsigned_abs());
        assert!((cancelled_us - pending_us).unsigned_abs() <= cancel_uncertainty_us);
        assert_eq!(clock.pending_adjustment().unwrap(), 0);
        println!("ESP_TIME {{\"kind\":\"pending\",\"name\":\"{name}\",\"request_us\":{request_us},\"elapsed_ns\":{elapsed_ns},\"pending_us\":{pending_us},\"cancelled_us\":{cancelled_us},\"request_start_ref_ns\":{requested},\"request_end_ref_ns\":{admitted},\"query_start_ref_ns\":{before},\"query_end_ref_ns\":{after},\"uncertainty_us\":{uncertainty_us},\"cancel_start_ref_ns\":{cancel_start_ref_ns},\"cancel_end_ref_ns\":{cancel_end_ref_ns},\"cancel_uncertainty_us\":{cancel_uncertainty_us}}}");
    }

    fn replacement(clock: &mut impl Control) {
        for request_us in [2_500_123i64, -2_500_123] {
            let before = reference();
            assert_eq!(clock.replace_adjustment(request_us).unwrap(), 0);
            assert_eq!(clock.replace_adjustment(i64::MAX), Err(Error::OutOfRange));
            let queried_us = clock.pending_adjustment().unwrap();
            let previous_us = clock.replace_adjustment(-request_us).unwrap();
            let current_us = clock.pending_adjustment().unwrap();
            let after = reference();
            let uncertainty_us = 2 + (after - before + TICK_NS).div_ceil(2_000_000);
            assert!((queried_us - request_us).unsigned_abs() <= uncertainty_us);
            assert!((previous_us - queried_us).unsigned_abs() <= uncertainty_us);
            assert!((current_us + request_us).unsigned_abs() <= uncertainty_us);
            clock.cancel_adjustment().unwrap();
            assert_eq!(clock.pending_adjustment().unwrap(), 0);
            println!("ESP_TIME {{\"kind\":\"replacement\",\"request_us\":{request_us},\"queried_us\":{queried_us},\"previous_us\":{previous_us},\"current_us\":{current_us},\"start_ref_ns\":{before},\"end_ref_ns\":{after},\"uncertainty_us\":{uncertainty_us},\"rejected_unchanged\":true}}");
        }
    }

    fn wait(clock: &mut impl Control, name: &str, action: i32) {
        let origin = Instant::now();
        let ready = Barrier::new(2);
        let (first, last, action_start_ref_ns, action_end_ref_ns) = thread::scope(|scope| {
            let sleeping = thread::Builder::new()
                .stack_size(8 * 1024)
                .spawn_scoped(scope, || {
                    ready.wait();
                    let first = read(origin);
                    thread::sleep(Duration::from_millis(600));
                    (first, read(origin))
                })
                .unwrap();
            ready.wait();
            thread::sleep(Duration::from_millis(100));
            let start = reference();
            match action {
                1 | -1 => {
                    assert_eq!(
                        clock.replace_adjustment(i64::from(action) * 100).unwrap(),
                        0
                    );
                    thread::sleep(Duration::from_millis(250));
                }
                2 | -2 => {
                    let now = SystemTime::now();
                    clock
                        .set(if action > 0 {
                            now + Duration::from_secs(3)
                        } else {
                            now - Duration::from_secs(3)
                        })
                        .unwrap();
                }
                _ => unreachable!(),
            }
            assert_eq!(clock.pending_adjustment().unwrap(), 0);
            let end = reference();
            let (first, last) = sleeping.join().unwrap();
            (first, last, start, end)
        });
        let requested_sleep_ns = 600_000_000u64;
        let reference_ns = last.reference - first.reference;
        let monotonic_ns = last.mono.checked_sub(first.mono).unwrap();
        let wall_ns = last.wall - first.wall;
        let expected_wall_shift_ns = if action.abs() == 2 {
            i64::from(action.signum()) * 3_000_000_000
        } else {
            i64::from(action) * 100_000
        };
        let uncertainty_ns = uncertainty(first, last);
        let sleep_start_ref_ns = first.reference;
        let sleep_end_ref_ns = last.reference;
        let sleep_start_span_ns = first.span;
        let sleep_end_span_ns = last.span;
        println!("ESP_TIME {{\"kind\":\"wait\",\"name\":\"{name}\",\"requested_sleep_ns\":{requested_sleep_ns},\"reference_ns\":{reference_ns},\"monotonic_ns\":{monotonic_ns},\"wall_ns\":{wall_ns},\"expected_wall_shift_ns\":{expected_wall_shift_ns},\"uncertainty_ns\":{uncertainty_ns},\"sleep_start_ref_ns\":{sleep_start_ref_ns},\"sleep_end_ref_ns\":{sleep_end_ref_ns},\"sleep_start_span_ns\":{sleep_start_span_ns},\"sleep_end_span_ns\":{sleep_end_span_ns},\"action_start_ref_ns\":{action_start_ref_ns},\"action_end_ref_ns\":{action_end_ref_ns}}}");
        assert!(action_start_ref_ns > first.reference + first.span);
        assert!(action_end_ref_ns < last.reference - last.span);
        assert!((monotonic_ns as i64 - reference_ns as i64).unsigned_abs() <= uncertainty_ns);
        assert!(
            (wall_ns - monotonic_ns as i64 - expected_wall_shift_ns).unsigned_abs()
                <= uncertainty_ns
        );
        assert!(reference_ns + uncertainty_ns >= requested_sleep_ns);
        assert!(reference_ns <= requested_sleep_ns + 50_000_000 + uncertainty_ns);
    }

    pub fn run() {
        assert_eq!(unsafe { esp_time_reference_start() }, 0);
        let mut clock = os::clock::open().unwrap();
        assert_eq!(clock.capabilities().slew_rate_ppm, Some(500));
        assert!(matches!(os::clock::open(), Err(Error::Busy)));
        let seed = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let before = reference();
        clock.set(seed).unwrap();
        let elapsed = SystemTime::now().duration_since(seed).unwrap();
        assert!(elapsed.as_nanos() <= u128::from(reference() - before + TICK_NS));
        println!("ESP_TIME {{\"kind\":\"begin\",\"schema\":1,\"tick_us\":1000,\"reference_hz\":1000000,\"slew_rate_ppm\":500}}");
        phase("baseline", 0);
        signed_phase(&mut clock, "positive", 4_000);
        signed_phase(&mut clock, "negative", -4_000);
        replacement(&mut clock);
        clock.replace_adjustment(2_000).unwrap();
        drop(clock);
        let mut clock = os::clock::open().unwrap();
        assert!(clock.pending_adjustment().unwrap() > 0);
        clock
            .set(SystemTime::now() + Duration::from_secs(1))
            .unwrap();
        assert_eq!(clock.pending_adjustment().unwrap(), 0);
        println!("ESP_TIME {{\"kind\":\"operations\",\"exclusive\":true,\"reopened\":true,\"drop_preserved\":true,\"set_cleared\":true}}");
        for (name, action) in [
            ("positive", 1),
            ("negative", -1),
            ("step_forward", 2),
            ("step_backward", -2),
        ] {
            wait(&mut clock, name, action);
        }
        let reference_elapsed_ns = reference();
        unsafe { esp_time_reference_stop() };
        println!("ESP_TIME {{\"kind\":\"complete\",\"schema\":1,\"reference_elapsed_ns\":{reference_elapsed_ns}}}");
    }
}
