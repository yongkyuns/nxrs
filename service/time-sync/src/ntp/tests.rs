use super::*;

const NONCE: [u8; 8] = *b"nxrsTIME";
// Independent wire vector: server receives at Unix +0.25s and transmits at
// +0.5s; precision is 2^-20 seconds, with no upstream delay or dispersion.
const REPLY: [u8; HEADER] = [
    0x24, 1, 0, 0xec, 0, 0, 0, 0, 0, 0, 0, 0, b'G', b'P', b'S', 0, 0x83, 0xaa, 0x7e, 0x80, 0, 0, 0,
    0, b'n', b'x', b'r', b's', b'T', b'I', b'M', b'E', 0x83, 0xaa, 0x7e, 0x80, 0x40, 0, 0, 0, 0x83,
    0xaa, 0x7e, 0x80, 0x80, 0, 0, 0,
];

fn config() -> Config {
    Config {
        timeout: Duration::from_secs(3),
        era_pivot: SystemTime::UNIX_EPOCH,
        drift_ppm: 0,
        clock_resolution: Duration::from_nanos(1),
    }
}

fn utc(seconds: u64, nanos: u32) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::new(seconds, nanos)
}

#[test]
fn raw_response_has_conservative_utc_and_error_at_receipt() {
    assert_eq!(
        response(
            &REPLY,
            NONCE,
            SystemTime::UNIX_EPOCH,
            Duration::from_secs(1)
        )
        .unwrap(),
        Some((utc(1, 0), Duration::from_nanos(500_000_955)))
    );
    let mut no_processing = REPLY;
    no_processing[32..40].copy_from_slice(&REPLY[40..48]);
    // Processing time is checked, but never used to narrow the return interval.
    assert_eq!(
        sample(&REPLY, SystemTime::UNIX_EPOCH, Duration::from_secs(1)),
        sample(
            &no_processing,
            SystemTime::UNIX_EPOCH,
            Duration::from_secs(1)
        )
    );
}

#[test]
fn timestamp_vectors_cover_rollover_and_pre_epoch_fractions() {
    let cases = [
        (
            [0x83, 0xaa, 0x7e, 0x7f, 0x40, 0, 0, 0],
            SystemTime::UNIX_EPOCH,
            SystemTime::UNIX_EPOCH - Duration::from_millis(750),
        ),
        (
            [0x83, 0xaa, 0x7e, 0x80, 0xff, 0xff, 0xff, 0xff],
            SystemTime::UNIX_EPOCH,
            utc(0, 999_999_999),
        ),
        (
            [0xff, 0xff, 0xff, 0xff, 0xc0, 0, 0, 0],
            utc(2_085_978_496, 0),
            utc(2_085_978_495, 750_000_000),
        ),
        (
            [0, 0, 0, 0, 0x80, 0, 0, 0],
            utc(2_085_978_496, 0),
            utc(2_085_978_496, 500_000_000),
        ),
        (
            [0, 0, 0, 0, 0x80, 0, 0, 0],
            SystemTime::UNIX_EPOCH - Duration::from_secs(2_208_988_800),
            SystemTime::UNIX_EPOCH - Duration::new(2_208_988_799, 500_000_000),
        ),
    ];
    for (wire, pivot, expected) in cases {
        assert_eq!(timestamp(&wire, pivot), Some(expected));
    }
    assert_eq!(timestamp(&[0; 8], utc(2_085_978_496, 0)), None);

    let mut packet = REPLY;
    packet[32..40].copy_from_slice(&[0xff, 0xff, 0xff, 0xff, 0xc0, 0, 0, 0]);
    packet[40..48].copy_from_slice(&[0, 0, 0, 0, 0x40, 0, 0, 0]);
    assert_eq!(
        sample(&packet, utc(2_085_978_496, 0), Duration::from_secs(1)),
        Some((
            utc(2_085_978_496, 750_000_000),
            Duration::from_nanos(500_000_955)
        ))
    );
}

#[test]
fn half_era_ties_use_fraction_and_reject_exact_ambiguity() {
    let pivot = utc(0, 500_000_000);
    assert_eq!(
        timestamp(&[0x03, 0xaa, 0x7e, 0x80, 0x40, 0, 0, 0], pivot),
        Some(utc(2_147_483_648, 250_000_000))
    );
    assert_eq!(
        timestamp(&[0x03, 0xaa, 0x7e, 0x80, 0xc0, 0, 0, 0], pivot),
        Some(SystemTime::UNIX_EPOCH - Duration::new(2_147_483_647, 250_000_000))
    );
    assert_eq!(
        timestamp(&[0x03, 0xaa, 0x7e, 0x80, 0x80, 0, 0, 0], pivot),
        None
    );
}

#[test]
fn signed_epoch_limits_are_checked_without_narrowing_valid_values() {
    if let Some(maximum) = SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(i64::MAX as u64))
    {
        assert_eq!(unix_parts(maximum), Some((i64::MAX, 0)));
        assert_eq!(
            timestamp(&[0x83, 0xaa, 0x7e, 0x7f, 0, 0, 0, 0], maximum),
            Some(maximum)
        );
        assert_eq!(
            timestamp(&[0x83, 0xaa, 0x7e, 0x80, 0, 0, 0, 0], maximum),
            None
        );
    }
    if let Some(minimum) = SystemTime::UNIX_EPOCH.checked_sub(Duration::from_secs(1 << 63)) {
        assert_eq!(unix_parts(minimum), Some((i64::MIN, 0)));
        assert_eq!(
            timestamp(&[0x83, 0xaa, 0x7e, 0x80, 0, 0, 0, 0], minimum),
            Some(minimum)
        );
        assert_eq!(
            timestamp(&[0x83, 0xaa, 0x7e, 0x7f, 0, 0, 0, 0], minimum),
            None
        );
    }
    assert_eq!(
        unix_parts(SystemTime::UNIX_EPOCH - Duration::from_nanos(1)),
        Some((-1, 999_999_999))
    );
}

#[test]
fn quality_rounds_up_and_negative_root_delay_cannot_improve_it() {
    let mut packet = REPLY;
    packet[7] = 1; // Half of one signed16.16 unit rounds up to 7630ns.
    packet[11] = 1; // One unsigned16.16 unit rounds up to 15259ns.
    assert_eq!(quality(&packet), Some(Duration::from_nanos(23_844)));
    packet[4..8].copy_from_slice(&(-1i32).to_be_bytes());
    assert_eq!(quality(&packet), Some(Duration::from_nanos(16_214)));
    packet[4..8].copy_from_slice(&i32::MIN.to_be_bytes());
    assert_eq!(quality(&packet), Some(Duration::from_nanos(16_214)));

    packet[4..8].copy_from_slice(&i32::MAX.to_be_bytes());
    packet[8..12].fill(0xff);
    packet[3] = (-128i8) as u8;
    assert_eq!(quality(&packet), Some(Duration::new(81_919, 999_977_115)));

    packet[4..12].fill(0);
    for (exponent, expected) in [
        (-128, Duration::from_nanos(2)),
        (-30, Duration::from_nanos(2)),
        (-29, Duration::from_nanos(3)),
        (-1, Duration::from_nanos(500_000_001)),
        (0, Duration::new(1, 1)),
        (63, Duration::new(1 << 63, 1)),
    ] {
        packet[3] = exponent as u8;
        assert_eq!(quality(&packet), Some(expected));
    }
    for exponent in [64, 127] {
        packet[3] = exponent;
        assert_eq!(quality(&packet), None);
    }
}

#[test]
fn elapsed_bound_includes_quantization_before_slow_clock_drift() {
    let mut config = config();
    config.drift_ppm = 100_000;
    config.clock_resolution = Duration::from_millis(1);
    assert_eq!(
        elapsed_bound(Duration::from_secs(1), config),
        Some(Duration::from_nanos(1_113_333_334))
    );
    config.drift_ppm = 1;
    config.clock_resolution = Duration::from_nanos(1);
    assert_eq!(
        elapsed_bound(Duration::from_nanos(1), config),
        Some(Duration::from_nanos(4))
    );
    assert_eq!(elapsed_bound(Duration::MAX, config), None);
    config.drift_ppm = 999_999;
    assert_eq!(
        elapsed_bound(Duration::from_secs(u64::MAX / 1_000_000 + 1), config),
        None
    );
}

#[test]
fn receipt_interval_covers_asymmetry_processing_and_server_error() {
    // One actual second: local slow clocks report 0.9s. The reply's transmit
    // timestamp is Unix +0.5s. Every possible return delay is covered, including
    // nearly all delay in either direction and a corrected earlier server stamp.
    for drift_ppm in [0, 100_000] {
        let config = Config {
            drift_ppm,
            ..config()
        };
        let measured = Duration::from_micros(1_000_000 - u64::from(drift_ppm));
        let elapsed = elapsed_bound(measured, config).unwrap();
        for processing_quarters in 0..=3 {
            let mut packet = REPLY;
            packet[32..40].copy_from_slice(match processing_quarters {
                0 => &[0x83, 0xaa, 0x7e, 0x80, 0x80, 0, 0, 0],
                1 => &[0x83, 0xaa, 0x7e, 0x80, 0x40, 0, 0, 0],
                2 => &[0x83, 0xaa, 0x7e, 0x80, 0, 0, 0, 0],
                _ => &[0x83, 0xaa, 0x7e, 0x7f, 0xc0, 0, 0, 0],
            });
            let (estimate, uncertainty) = sample(&packet, config.era_pivot, elapsed).unwrap();
            for return_millis in [0, 1, 250, 500, 999, 1000] {
                let received = utc(0, 500_000_000) + Duration::from_millis(return_millis);
                for actual in [
                    received - Duration::from_nanos(900),
                    received + Duration::from_nanos(900),
                ] {
                    let error = actual
                        .duration_since(estimate)
                        .unwrap_or_else(|error| error.duration());
                    assert!(error <= uncertainty);
                }
            }
        }
    }
}

#[test]
fn malformed_packets_and_impossible_timestamp_pairs_are_ignored() {
    for length in [0, 1, 23, 47, 49] {
        let mut packet = [0; HEADER + 1];
        packet[..HEADER].copy_from_slice(&REPLY);
        assert!(response(
            &packet[..length],
            NONCE,
            config().era_pivot,
            Duration::from_secs(1)
        )
        .unwrap()
        .is_none());
    }
    for (index, value) in [(0, 0x1c), (0, 0x23), (24, 0)] {
        let mut packet = REPLY;
        packet[index] = value;
        assert!(
            response(&packet, NONCE, config().era_pivot, Duration::from_secs(1))
                .unwrap()
                .is_none()
        );
    }
    for range in [32..40, 40..48] {
        let mut packet = REPLY;
        packet[range].fill(0);
        assert_eq!(
            sample(&packet, config().era_pivot, Duration::from_secs(1)),
            None
        );
    }
    let mut packet = REPLY;
    packet[36] = 0xc0; // Receive +0.75s after transmit +0.5s.
    assert_eq!(
        sample(&packet, config().era_pivot, Duration::from_secs(1)),
        None
    );
    assert_eq!(
        sample(&REPLY, config().era_pivot, Duration::from_millis(249)),
        None
    );
    assert_eq!(sample(&REPLY, config().era_pivot, Duration::MAX), None);
}

#[test]
fn kod_checks_origin_before_status_and_does_not_read_undefined_timestamps() {
    let mut packet = REPLY;
    packet[0] = 0xe4;
    packet[1] = 0;
    packet[32..48].fill(0);
    packet[12..16].copy_from_slice(b"RATE");
    for (poll, seconds) in [
        (-128, 64),
        (-1, 64),
        (0, 64),
        (6, 64),
        (10, 1024),
        (13, 8192),
        (127, 8192),
    ] {
        packet[2] = poll as u8;
        assert!(matches!(
            response(&packet, NONCE, config().era_pivot, Duration::ZERO),
            Err(Error::RateLimited { minimum_interval }) if minimum_interval == Duration::from_secs(seconds)
        ));
    }
    for code in [b"DENY", b"RSTR"] {
        packet[12..16].copy_from_slice(code);
        assert!(matches!(
            response(&packet, NONCE, config().era_pivot, Duration::ZERO),
            Err(Error::Denied)
        ));
    }
    packet[24] ^= 1;
    assert!(response(&packet, NONCE, config().era_pivot, Duration::ZERO)
        .unwrap()
        .is_none());
    packet[24] ^= 1;
    packet[12..16].copy_from_slice(b"XNEW");
    assert!(response(&packet, NONCE, config().era_pivot, Duration::ZERO)
        .unwrap()
        .is_none());
}

#[test]
fn unsynchronized_and_unsupported_leap_responses_are_explicit() {
    for stratum in [16, 255] {
        let mut packet = REPLY;
        packet[1] = stratum;
        assert!(matches!(
            response(&packet, NONCE, config().era_pivot, Duration::from_secs(1)),
            Err(Error::Unsynchronized)
        ));
    }
    for leap in 1..=3 {
        let mut packet = REPLY;
        packet[0] |= leap << 6;
        let error =
            response(&packet, NONCE, config().era_pivot, Duration::from_secs(1)).unwrap_err();
        if leap == 3 {
            assert!(matches!(error, Error::Unsynchronized));
        } else {
            assert!(matches!(error, Error::UnsupportedLeap));
        }
    }
}
