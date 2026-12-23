use super::*;
use peripheral::gnss::aiding::{Artifact, FormatId, Product};

// Exact-byte historical subset, not current ephemeris. Provenance and upstream
// license are beside the fixture; no freshness or receiver acceptance is claimed.
const HISTORICAL: &[u8; 792] = include_bytes!("../fixtures/pyubx2-gps-20210201.ubx");

fn artifact(product: Product, data: Vec<u8>) -> Artifact {
    Artifact {
        format: AIDING_FORMAT,
        product,
        data: data.into_boxed_slice(),
    }
}

// Synthetic MGA-ANO records exercise transport and date selection only. The
// opaque bytes deliberately are not a prediction and must never be used on RF.
fn ano(sv: u8, year: u8, month: u8, day: u8, marker: u8) -> Vec<u8> {
    let mut payload = [0u8; 76];
    payload[2..7].copy_from_slice(&[sv, 0, year, month, day]);
    payload[8..72].fill(marker);
    frame(0x13, 0x20, &payload)
}

fn today(sv: u8) -> Vec<u8> {
    ano(sv, 26, 11, 28, sv)
}

fn advance_to(
    driver: &mut Driver<Stream>,
    now: Instant,
    now_us: u64,
    until: Instant,
) -> (Instant, u64) {
    let writes = driver.io().writes;
    assert_eq!(
        driver.advance_aiding(now, now_us).unwrap(),
        Progress::WaitingUntil(until)
    );
    assert_eq!(
        driver.io().writes,
        writes,
        "pacing must not poll the writer"
    );
    (
        until,
        now_us + crate::aiding::ceil_micros(until - now).unwrap(),
    )
}

fn finish(driver: &mut Driver<Stream>, mut now: Instant, mut now_us: u64) -> Progress {
    for _ in 0..10_000 {
        let writes = driver.io().writes;
        let progress = driver.advance_aiding(now, now_us).unwrap();
        assert!(
            driver.io().writes - writes <= 1,
            "one bounded write per advance"
        );
        match progress {
            Progress::WritingUntil(until) => {
                assert!(until > now);
                now += Duration::from_micros(100);
                now_us += 100;
            }
            Progress::WaitingUntil(until) => {
                assert!(until > now);
                (now, now_us) = advance_to(driver, now, now_us, until);
            }
            Progress::Complete(_) => return progress,
            _ => panic!("unexpected transfer state: {progress:?}"),
        }
    }
    panic!("artifact did not complete within its bounded fixture steps")
}

#[test]
fn historical_live_frames_stream_without_copy_and_replace_captured_time() {
    let mut driver = Driver::new(Stream::default());
    let capabilities = driver.aiding_capabilities().artifact.unwrap();
    assert_eq!(capabilities.format, FormatId(*b"MGA1"));
    assert!(capabilities.live && capabilities.predicted);
    assert_eq!(capabilities.max_bytes, 64 * 1024);
    let input = artifact(Product::Live, HISTORICAL.to_vec());
    let address = input.data.as_ptr() as usize;
    let now = Instant::now();
    driver
        .begin_artifact(
            input,
            TimeAid {
                max_age: Duration::from_secs(12),
                ..time()
            },
            1_000_000,
            now + Duration::from_secs(30),
        )
        .unwrap();
    assert_eq!(driver.io().writes, 0);
    assert_eq!(
        driver.begin_aiding(Aid::Time(time()), 1_000_000, now + Duration::from_secs(1)),
        Err(SubmitError::Busy)
    );

    driver.io_mut().blocked = true;
    let Progress::WritingUntil(write_deadline) = driver.advance_aiding(now, 1_000_000).unwrap()
    else {
        panic!("blocked artifact must expose its frame deadline")
    };
    assert!(write_deadline >= now + Duration::from_secs(1));
    assert!(write_deadline < now + Duration::from_secs(2));
    driver.io_mut().blocked = false;
    driver.io_mut().max_write = 3;
    assert_eq!(
        driver
            .advance_aiding(now + Duration::from_millis(200), 1_200_000)
            .unwrap(),
        Progress::WritingUntil(write_deadline)
    );
    assert_eq!(
        finish(&mut driver, now + Duration::from_millis(400), 1_400_000),
        Progress::Complete(Ok(Outcome::Unconfirmed))
    );

    let sent = &driver.io().sent;
    assert_eq!(sent.len(), 11);
    assert_ne!(sent[0], HISTORICAL[..32]);
    assert_eq!(&sent[0][10..17], &[0xea, 0x07, 11, 28, 12, 34, 56]);
    assert_eq!(
        u32::from_le_bytes(sent[0][18..22].try_into().unwrap()),
        989_000_000
    );
    assert_eq!(&sent[0][6..10], &[0x10, 0, 0, 0x80]);
    for (index, original) in HISTORICAL[32..].chunks_exact(76).enumerate() {
        assert_eq!(sent[index + 1], original);
        assert!(driver
            .io()
            .write_addresses
            .contains(&(address + 32 + index * 76)));
    }
    assert_eq!(
        driver.advance_aiding(now, 1_000_000).unwrap(),
        Progress::Idle
    );
}

#[test]
fn live_ephemeris_and_almanac_share_satellite_ids_only_within_each_constellation() {
    let record = |id, subtype, sv, size| {
        let mut payload = vec![0; size];
        payload[..3].copy_from_slice(&[subtype, 0, sv]);
        frame(0x13, id, &payload)
    };
    let mut frames = Vec::new();
    // Wire IDs and payload lengths from the M9 interface specification.
    for (id, eph_len, alm_len) in [
        (0, 68, 36),
        (2, 76, 32),
        (3, 88, 40),
        (5, 68, 36),
        (6, 48, 36),
    ] {
        frames.push(record(id, 1, 10, eph_len));
        frames.push(record(id, 2, 10, alm_len));
    }
    frames.push(record(3, 1, 37, 88)); // Above the old GPS mask's 32-bit limit.
    let data = frames.concat();
    let mut driver = Driver::new(Stream::default());
    let now = Instant::now();
    driver
        .begin_artifact(
            artifact(Product::Live, data.clone()),
            time(),
            1_000_000,
            now + Duration::from_secs(30),
        )
        .unwrap();
    assert_eq!(
        finish(&mut driver, now, 1_000_000),
        Progress::Complete(Ok(Outcome::Unconfirmed))
    );
    assert_eq!(&driver.io().sent[1..], frames);
    for invalid in [
        [data.clone(), frames[2].clone()].concat(), // Duplicate Galileo ephemeris.
        [data.clone(), frames[3].clone()].concat(), // Duplicate Galileo almanac.
        [data.clone(), record(3, 1, 38, 88)].concat(), // M9 D1/D2 limit.
        [data, record(5, 2, 11, 36)].concat(),      // Outside QZSS numbering.
        frames[3].clone(), // An almanac alone cannot satisfy a live orbit request.
    ] {
        let writes = driver.io().writes;
        assert_eq!(
            driver.begin_artifact(
                artifact(Product::Live, invalid),
                time(),
                1_000_000,
                now + Duration::from_secs(30),
            ),
            Err(SubmitError::InvalidInput)
        );
        assert_eq!(driver.io().writes, writes);
    }
}

#[test]
fn all_current_day_predicted_records_and_optional_almanac_are_sent_in_order() {
    let first = today(2);
    let second = today(31);
    let mut almanac = [0; 36];
    almanac[..3].copy_from_slice(&[2, 0, 5]);
    let almanac = frame(0x13, 0, &almanac);
    let data = [
        ano(2, 26, 11, 27, 0x17),
        first.clone(),
        ano(31, 26, 11, 29, 0x29),
        HISTORICAL[..32].to_vec(),
        almanac.clone(),
        second.clone(),
        ano(4, 26, 12, 1, 0x31),
    ]
    .concat();
    let mut driver = Driver::new(Stream::default());
    driver.io_mut().max_write = 7;
    let now = Instant::now();
    driver
        .begin_artifact(
            artifact(Product::Predicted, data),
            time(),
            1_000_000,
            now + Duration::from_secs(30),
        )
        .unwrap();
    assert_eq!(
        finish(&mut driver, now, 1_000_000),
        Progress::Complete(Ok(Outcome::Unconfirmed))
    );
    assert_eq!(&driver.io().sent[1..], &[first, almanac, second]);
}

#[test]
fn complete_artifact_is_validated_before_any_initialization_write() {
    let mut bad_checksum = HISTORICAL.to_vec();
    *bad_checksum.last_mut().unwrap() ^= 1;
    let mut wrong_version = HISTORICAL[38..106].to_vec();
    wrong_version[1] = 1;
    let mut wrong_sv = HISTORICAL[38..106].to_vec();
    wrong_sv[2] = 33;
    let mut wrong_type = HISTORICAL[38..106].to_vec();
    wrong_type[0] = 7;
    for (data, expected) in [
        (vec![], SubmitError::InvalidInput),
        (vec![0; MAX_AIDING_BYTES + 1], SubmitError::InvalidInput),
        (bad_checksum, SubmitError::InvalidInput),
        (HISTORICAL[..791].to_vec(), SubmitError::InvalidInput),
        (
            [HISTORICAL.as_slice(), &[0]].concat(),
            SubmitError::InvalidInput,
        ),
        (
            [HISTORICAL.to_vec(), frame(6, 0x8a, &[0, 1, 0, 0])].concat(),
            SubmitError::Unsupported,
        ),
        (
            [HISTORICAL.to_vec(), frame(0x13, 0, &wrong_version)].concat(),
            SubmitError::Unsupported,
        ),
        (
            [HISTORICAL.to_vec(), frame(0x13, 0, &wrong_sv)].concat(),
            SubmitError::InvalidInput,
        ),
        (
            [HISTORICAL.to_vec(), frame(0x13, 0, &wrong_type)].concat(),
            SubmitError::Unsupported,
        ),
        (
            [HISTORICAL.to_vec(), frame(0x13, 0, &HISTORICAL[38..105])].concat(),
            SubmitError::InvalidInput,
        ),
        (today(1), SubmitError::Unsupported),
    ] {
        let mut driver = Driver::new(Stream::default());
        assert_eq!(
            driver.begin_artifact(
                artifact(Product::Live, data),
                time(),
                1_000_000,
                Instant::now() + Duration::from_secs(30)
            ),
            Err(expected)
        );
        assert_eq!(driver.io().writes, 0);
        assert_eq!(
            driver.advance_aiding(Instant::now(), 1_000_000).unwrap(),
            Progress::Idle
        );
    }
    let mut driver = Driver::new(Stream::default());
    let mut input = artifact(Product::Live, HISTORICAL.to_vec());
    input.format = FormatId(*b"TEST");
    assert_eq!(
        driver.begin_artifact(
            input,
            time(),
            1_000_000,
            Instant::now() + Duration::from_secs(30)
        ),
        Err(SubmitError::Unsupported)
    );
    assert_eq!(driver.io().writes, 0);
}

#[test]
fn live_support_layouts_are_forwarded_without_claiming_orbital_validity() {
    let mut expected = vec![HISTORICAL[32..108].to_vec()];
    for (kind, length) in [(2, 36), (4, 40), (5, 20), (6, 16)] {
        // Structural wire fixtures only: these zero-filled fields do not
        // represent an operational almanac, health, UTC, or ionosphere model.
        let mut payload = vec![0; length];
        payload[0] = kind;
        if kind == 2 {
            payload[2] = 1;
        }
        expected.push(frame(0x13, 0, &payload));
    }
    let mut driver = Driver::new(Stream::default());
    let now = Instant::now();
    driver
        .begin_artifact(
            artifact(Product::Live, expected.concat()),
            time(),
            1_000_000,
            now + Duration::from_secs(30),
        )
        .unwrap();
    assert_eq!(
        finish(&mut driver, now, 1_000_000),
        Progress::Complete(Ok(Outcome::Unconfirmed))
    );
    assert_eq!(&driver.io().sent[1..], expected);
}

#[test]
fn missing_predicted_day_expired_time_and_ambiguous_date_fail_without_output() {
    for data in [ano(1, 26, 11, 27, 1), ano(1, 26, 11, 29, 1)] {
        let mut driver = Driver::new(Stream::default());
        assert_eq!(
            driver.begin_artifact(
                artifact(Product::Predicted, data),
                time(),
                1_000_000,
                Instant::now() + Duration::from_secs(30)
            ),
            Err(SubmitError::Expired)
        );
        assert_eq!(driver.io().writes, 0);
    }
    let midnight = time().unix_time_ms.div_euclid(86_400_000) * 86_400_000;
    for (source, now_us, expected) in [
        (time(), 61_000_001, SubmitError::Expired),
        (
            TimeAid {
                unix_time_ms: midnight + 100,
                uncertainty: Duration::from_secs(45),
                ..time()
            },
            1_000_000,
            SubmitError::InvalidInput,
        ),
        (
            TimeAid {
                unix_time_ms: midnight + 86_399_900,
                uncertainty: Duration::from_secs(45),
                ..time()
            },
            1_000_000,
            SubmitError::InvalidInput,
        ),
    ] {
        let mut driver = Driver::new(Stream::default());
        assert_eq!(
            driver.begin_artifact(
                artifact(Product::Predicted, today(1)),
                source,
                now_us,
                Instant::now() + Duration::from_secs(30)
            ),
            Err(expected)
        );
        assert_eq!(driver.io().writes, 0);
    }

    // Admission identifies a day, but the conservative initial-frame receipt
    // window crosses midnight. Revalidation must precede even the first byte.
    let mut driver = Driver::new(Stream::default());
    let now = Instant::now();
    driver
        .begin_artifact(
            artifact(Product::Predicted, today(1)),
            TimeAid {
                unix_time_ms: midnight + 86_399_500,
                ..time()
            },
            1_000_000,
            now + Duration::from_secs(30),
        )
        .unwrap();
    assert_eq!(
        driver.advance_aiding(now, 1_000_000).unwrap(),
        Progress::Complete(Err(SubmitError::InvalidInput))
    );
    assert_eq!(driver.io().writes, 0);
}

#[test]
fn predicted_dates_versions_constellations_and_duplicate_svs_are_validated() {
    let mut wrong_version = today(2)[6..82].to_vec();
    wrong_version[1] = 1;
    let mut wrong_gnss = today(2)[6..82].to_vec();
    wrong_gnss[3] = 2;
    let mut wrong_type = today(2)[6..82].to_vec();
    wrong_type[0] = 1;
    for (data, expected) in [
        (ano(2, 26, 2, 29, 2), SubmitError::InvalidInput),
        (ano(2, 100, 2, 29, 2), SubmitError::InvalidInput),
        (ano(2, 26, 13, 1, 2), SubmitError::InvalidInput),
        (ano(0, 26, 11, 28, 2), SubmitError::InvalidInput),
        (ano(33, 26, 11, 28, 2), SubmitError::InvalidInput),
        (frame(0x13, 0x20, &wrong_version), SubmitError::Unsupported),
        (frame(0x13, 0x20, &wrong_gnss), SubmitError::Unsupported),
        (frame(0x13, 0x20, &wrong_type), SubmitError::Unsupported),
        (
            frame(0x13, 0x20, &today(2)[6..81]),
            SubmitError::InvalidInput,
        ),
        ([today(2), today(2)].concat(), SubmitError::InvalidInput),
        (HISTORICAL.to_vec(), SubmitError::Unsupported),
    ] {
        let mut driver = Driver::new(Stream::default());
        // Include a selectable valid prefix: invalid unselected future/past
        // records must still be rejected before the prefix reaches the UART.
        assert_eq!(
            driver.begin_artifact(
                artifact(Product::Predicted, [today(1), data].concat()),
                time(),
                1_000_000,
                Instant::now() + Duration::from_secs(30)
            ),
            Err(expected)
        );
        assert_eq!(driver.io().writes, 0);
    }
    let mut driver = Driver::new(Stream::default());
    assert_eq!(
        driver.begin_artifact(
            artifact(
                Product::Live,
                [HISTORICAL[32..108].to_vec(), HISTORICAL[32..108].to_vec()].concat()
            ),
            time(),
            1_000_000,
            Instant::now() + Duration::from_secs(30)
        ),
        Err(SubmitError::InvalidInput)
    );
    assert_eq!(driver.io().writes, 0);

    // A leap-day record is structurally valid, even though it is not selected.
    let now = Instant::now();
    driver
        .begin_artifact(
            artifact(Product::Predicted, [ano(2, 0, 2, 29, 2), today(1)].concat()),
            time(),
            1_000_000,
            now + Duration::from_secs(30),
        )
        .unwrap();
    assert_eq!(
        finish(&mut driver, now, 1_000_000),
        Progress::Complete(Ok(Outcome::Unconfirmed))
    );
    assert_eq!(driver.io().sent.len(), 2);
}

#[test]
fn predicted_day_rounds_fractional_uncertainty_outward_at_midnight() {
    let midnight = time().unix_time_ms.div_euclid(86_400_000) * 86_400_000;
    for (milliseconds, uncertainty, expected) in [
        (1, Duration::ZERO, Ok(())),
        (1, Duration::from_nanos(1), Err(SubmitError::InvalidInput)),
        (2, Duration::from_nanos(1), Ok(())),
        (86_399_998, Duration::ZERO, Ok(())),
        (
            86_399_998,
            Duration::from_nanos(1),
            Err(SubmitError::InvalidInput),
        ),
        (43_200_000, Duration::MAX, Err(SubmitError::InvalidInput)),
    ] {
        let mut driver = Driver::new(Stream::default());
        let source = TimeAid {
            unix_time_ms: midnight + milliseconds,
            uncertainty,
            ..time()
        };
        assert_eq!(
            driver.begin_artifact(
                artifact(Product::Predicted, today(1)),
                source,
                1_000_000,
                Instant::now() + Duration::from_secs(30)
            ),
            expected
        );
        assert_eq!(driver.io().writes, 0);
        driver.cancel_aiding().unwrap();
    }
}

#[test]
fn every_gps_sv_in_a_daily_product_is_sent() {
    let expected: Vec<_> = (1..=32).map(today).collect();
    let mut driver = Driver::new(Stream::default()).with_uart_baud(9_600);
    let now = Instant::now();
    driver
        .begin_artifact(
            artifact(Product::Predicted, expected.concat()),
            TimeAid {
                max_age: Duration::from_secs(12),
                ..time()
            },
            1_000_000,
            now + Duration::from_secs(30),
        )
        .unwrap();
    assert_eq!(
        finish(&mut driver, now, 1_000_000),
        Progress::Complete(Ok(Outcome::Unconfirmed))
    );
    assert_eq!(&driver.io().sent[1..], expected);
}

#[test]
fn predicted_day_and_time_are_revalidated_between_frames() {
    let midnight = time().unix_time_ms.div_euclid(86_400_000) * 86_400_000;
    for (source, expected) in [
        (
            TimeAid {
                unix_time_ms: midnight + 86_397_500,
                ..time()
            },
            SubmitError::InvalidInput,
        ),
        (
            TimeAid {
                max_age: Duration::from_millis(1_500),
                ..time()
            },
            SubmitError::Expired,
        ),
    ] {
        let data: Vec<_> = (1..=32).map(today).collect();
        let mut driver = Driver::new(Stream::default()).with_uart_baud(9_600);
        let now = Instant::now();
        driver
            .begin_artifact(
                artifact(Product::Predicted, data.concat()),
                source,
                1_000_000,
                now + Duration::from_secs(30),
            )
            .unwrap();
        assert_eq!(
            finish(&mut driver, now, 1_000_000),
            Progress::Complete(Err(expected))
        );
        assert!(driver.io().sent.len() > 1 && driver.io().sent.len() < 33);
        assert!(
            driver.io().pending.is_empty(),
            "stop at a complete frame boundary"
        );
        driver.cancel_aiding().unwrap();
    }
}

#[test]
fn nav_satellite_and_pulse_reports_continue_during_pacing_and_orbit_partial_write() {
    let mut driver = configured();
    driver.io_mut().sent.clear();
    let now = Instant::now();
    driver
        .begin_artifact(
            artifact(Product::Predicted, [today(2), today(31)].concat()),
            time(),
            1_000_000,
            now + Duration::from_secs(30),
        )
        .unwrap();
    let Progress::WaitingUntil(until) = driver.advance_aiding(now, 1_000_000).unwrap() else {
        panic!("initial time must be followed by a pacing wait")
    };
    let (now, now_us) = advance_to(&mut driver, now, 1_000_000, until);
    driver.io_mut().max_write = 3;
    assert!(matches!(
        driver.advance_aiding(now, now_us).unwrap(),
        Progress::WritingUntil(_)
    ));
    driver.io_mut().input.extend(frame(1, 7, &timed_pvt(1_000)));
    let mut pulse = [0; 16];
    pulse[..4].copy_from_slice(&1_000u32.to_le_bytes());
    driver.io_mut().input.extend(frame(0x0d, 1, &pulse));
    driver
        .io_mut()
        .input
        .extend(frame(1, 0x35, &[0xe8, 3, 0, 0, 1, 0, 0, 0]));
    // Delayed positive/negative replies have no authority over this transaction.
    acknowledge(&mut driver, 0x10, true, 0);
    driver
        .io_mut()
        .input
        .extend(frame(0x13, 0x60, &[1, 0, 0, 0x20, 0, 0, 2, 0]));
    driver
        .io_mut()
        .input
        .extend(frame(0x13, 0x60, &[0, 0, 5, 0x20, 0, 0, 2, 0]));
    let (mut fixes, mut times, mut pulses, mut satellites) = (0, 0, 0, 0);
    while !driver.io().input.is_empty() {
        driver
            .read_available(|report| match report.unwrap() {
                Report::Fix(_) => fixes += 1,
                Report::NoFix { .. } => panic!("expected a position fix"),
                Report::Time(_) => times += 1,
                Report::Pulse(value) => {
                    assert_eq!(value, Some(TimePulse::Gps(1_000)));
                    pulses += 1;
                }
                Report::Satellites(_) => satellites += 1,
            })
            .unwrap();
    }
    assert_eq!((fixes, times, pulses, satellites), (1, 1, 1, 1));
    assert_eq!(
        finish(&mut driver, now, now_us),
        Progress::Complete(Ok(Outcome::Unconfirmed))
    );
    assert_eq!(&driver.io().sent[1..], &[today(2), today(31)]);
}

#[test]
fn artifact_partial_frame_cancel_or_timeout_quarantines_transport() {
    for orbit_frame in [false, true] {
        for cancel in [false, true] {
            let mut driver = configured();
            let mut now = Instant::now();
            let mut now_us = 1_000_000;
            driver
                .begin_artifact(
                    artifact(Product::Live, HISTORICAL.to_vec()),
                    time(),
                    now_us,
                    now + Duration::from_secs(30),
                )
                .unwrap();
            if orbit_frame {
                let Progress::WaitingUntil(until) = driver.advance_aiding(now, now_us).unwrap()
                else {
                    panic!("expected interframe pause")
                };
                (now, now_us) = advance_to(&mut driver, now, now_us, until);
            }
            driver.io_mut().max_write = 3;
            assert!(matches!(
                driver.advance_aiding(now, now_us).unwrap(),
                Progress::WritingUntil(_)
            ));
            let writes = driver.io().writes;
            if cancel {
                assert_eq!(driver.cancel_aiding(), Err(DriverError::Io));
            } else {
                assert_eq!(
                    driver.advance_aiding(now + Duration::from_secs(2), now_us + 2_000_000),
                    Err(DriverError::Io)
                );
            }
            assert_eq!(
                driver.restore(now + Duration::from_secs(3)),
                Err(DriverError::Io)
            );
            assert_eq!(driver.io().writes, writes);
            assert_eq!(
                driver.begin_aiding(Aid::Time(time()), now_us, now + Duration::from_secs(3)),
                Err(SubmitError::Io)
            );
        }
    }
}

#[test]
fn artifact_cancel_and_deadline_between_frames_preserve_safe_seed_writes() {
    for cancel in [false, true] {
        let mut driver = Driver::new(Stream::default());
        let now = Instant::now();
        let deadline = now + Duration::from_millis(5);
        driver
            .begin_artifact(
                artifact(Product::Live, HISTORICAL.to_vec()),
                time(),
                1_000_000,
                deadline,
            )
            .unwrap();
        assert!(matches!(
            driver.advance_aiding(now, 1_000_000).unwrap(),
            Progress::WaitingUntil(_)
        ));
        if cancel {
            driver.cancel_aiding().unwrap();
        } else {
            assert_eq!(
                driver.advance_aiding(deadline, 1_005_000).unwrap(),
                Progress::Complete(Ok(Outcome::TimedOut))
            );
        }
        assert_eq!(driver.io().sent.len(), 1);
        driver
            .begin_aiding(Aid::Time(time()), 1_005_000, now + Duration::from_secs(1))
            .unwrap();
        assert_eq!(
            driver.advance_aiding(deadline, 1_005_000).unwrap(),
            Progress::Complete(Ok(Outcome::Unconfirmed))
        );
        assert_eq!(driver.io().sent.len(), 2);
    }
}
