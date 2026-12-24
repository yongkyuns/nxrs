use super::*;
use std::{collections::VecDeque, vec::Vec};

mod aiding;

// Independent M9 SPG4.04/protocol32.01 wire fixtures; no codec packet builders.
fn frame(class: u8, id: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = std::vec![0xb5, 0x62, class, id];
    out.extend((payload.len() as u16).to_le_bytes());
    out.extend(payload);
    let (a, b) = out[2..].iter().fold((0u8, 0u8), |(a, b), x| {
        let a = a.wrapping_add(*x);
        (a, b.wrapping_add(a))
    });
    out.extend([a, b]);
    out
}
fn pvt(epoch: u32) -> [u8; 92] {
    let mut p = [0; 92];
    p[..4].copy_from_slice(&epoch.to_le_bytes());
    p[20] = 3;
    p[21] = 1;
    p[24..28].copy_from_slice(&(-115_166_667i32).to_le_bytes());
    p[28..32].copy_from_slice(&481_173_000i32.to_le_bytes());
    p[60..64].copy_from_slice(&5144i32.to_le_bytes());
    p[64..68].copy_from_slice(&9_000_000i32.to_le_bytes());
    p[68..72].copy_from_slice(&100u32.to_le_bytes());
    p[72..76].copy_from_slice(&100_000u32.to_le_bytes());
    p
}

fn timed_pvt(epoch: u32) -> [u8; 92] {
    let mut payload = pvt(epoch);
    payload[4..6].copy_from_slice(&2026u16.to_le_bytes());
    payload[6..11].copy_from_slice(&[1, 1, 0, 0, 0]);
    payload[11] = 7;
    payload[12..16].copy_from_slice(&25u32.to_le_bytes());
    payload
}

fn decode_pvt(
    payload: &[u8],
) -> (
    Vec<peripheral::gnss::TimeReport>,
    Vec<Result<NavPvt, DriverError>>,
) {
    let mut times = Vec::new();
    let mut fixes = Vec::new();
    ubx::Decoder::default().consume(&frame(1, 7, payload), &mut |event| match event {
        ubx::Event::Time(time) => times.push(time),
        ubx::Event::NavPvt(fix) => fixes.push(fix.copied()),
        ubx::Event::NoFix(_) => fixes.push(Err(DriverError::NoFix)),
        _ => {}
    });
    (times, fixes)
}

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    Nak,
    WrongReadback,
    Silent,
}
struct Stream {
    input: VecDeque<u8>,
    tx: Vec<u8>,
    rate: u8,
    baud: u32,
    reads: usize,
    commands: usize,
    fault: Fault,
    changed: bool,
}
impl Default for Stream {
    fn default() -> Self {
        Self {
            input: VecDeque::new(),
            tx: Vec::new(),
            rate: 7,
            baud: 38_400,
            reads: 0,
            commands: 0,
            fault: Fault::None,
            changed: false,
        }
    }
}
impl Read for Stream {
    fn read(&mut self, target: &mut [u8]) -> std::io::Result<usize> {
        self.reads += 1;
        if self.input.is_empty() {
            return Err(ErrorKind::WouldBlock.into());
        }
        let count = target.len().min(11).min(self.input.len());
        for item in &mut target[..count] {
            *item = self.input.pop_front().unwrap();
        }
        Ok(count)
    }
}
impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let count = bytes.len().min(3);
        self.tx.extend(&bytes[..count]);
        if self.tx.len() < 6 {
            return Ok(count);
        }
        let length = u16::from_le_bytes([self.tx[4], self.tx[5]]) as usize;
        if self.tx.len() < length + 8 {
            return Ok(count);
        }
        assert_eq!(&self.tx[..3], &[0xb5, 0x62, 6]);
        assert_eq!(frame(6, self.tx[3], &self.tx[6..6 + length]), self.tx);
        self.commands += 1;
        if self.fault != Fault::Silent {
            if self.tx[10..14] == [1, 0, 0x52, 0x40] {
                match self.tx[3] {
                    0x8b => {
                        assert_eq!(&self.tx[6..10], &[0, 0, 0, 0]);
                        let mut reply = vec![1, 0, 0, 0, 1, 0, 0x52, 0x40];
                        reply.extend(self.baud.to_le_bytes());
                        self.input.extend(frame(6, 0x8b, &reply));
                    }
                    0x8a => {
                        assert_eq!(&self.tx[6..10], &[0, 1, 0, 0]);
                        self.baud = u32::from_le_bytes(self.tx[14..18].try_into().unwrap());
                        // The ACK can be lost when the receiver changes baud.
                    }
                    _ => panic!("unexpected receiver command"),
                }
                self.tx.clear();
                return Ok(count);
            }
            match self.tx[3] {
                0x8b => {
                    assert_eq!(&self.tx[6..14], &[0, 0, 0, 0, 7, 0, 0x91, 0x20]);
                    let rate = if self.changed && self.fault == Fault::WrongReadback {
                        self.rate.wrapping_add(1)
                    } else {
                        self.rate
                    };
                    self.fault = Fault::None;
                    self.input
                        .extend(frame(6, 0x8b, &[1, 0, 0, 0, 7, 0, 0x91, 0x20, rate]));
                }
                0x8a => {
                    assert_eq!(&self.tx[6..14], &[0, 1, 0, 0, 7, 0, 0x91, 0x20]);
                    let nak = self.fault == Fault::Nak;
                    if !nak {
                        self.rate = self.tx[14];
                        self.changed = true;
                    }
                    if self.fault != Fault::WrongReadback {
                        self.fault = Fault::None;
                    }
                    self.input.extend(frame(5, u8::from(!nak), &[6, 0x8a]));
                }
                _ => panic!("unexpected receiver command"),
            }
        }
        self.tx.clear();
        Ok(count)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn deadline() -> Instant {
    Instant::now() + Duration::from_millis(40)
}

#[test]
fn nav_pvt_only_exports_resolved_utc_and_preserves_negative_fraction() {
    let mut payload = pvt(1000);
    payload[4..6].copy_from_slice(&2026u16.to_le_bytes());
    payload[6..11].copy_from_slice(&[1, 1, 0, 0, 0]);
    payload[16..20].copy_from_slice(&(-100_000_000i32).to_le_bytes());
    let mut decoder = ubx::Decoder::default();
    for (flags, expected) in [(3, None), (6, None), (7, Some(1_767_225_599_900))] {
        payload[11] = flags;
        let mut report = None;
        decoder.consume(&frame(1, 7, &payload), &mut |event| {
            if let ubx::Event::NavPvt(value) = event {
                report = Some(value.unwrap().receiver_utc_ms);
            }
        });
        assert_eq!(report, Some(expected));
    }
}

#[test]
fn utc_is_reported_independently_of_position_admission() {
    let expected = peripheral::gnss::TimeReport {
        epoch_ms: 1_000,
        unix_seconds: 1_767_225_600,
        nanoseconds: 0,
        time_accuracy_ns: 25,
    };
    for (offset, value) in [(20, 0), (20, 1), (20, 5), (20, 0xff), (21, 0), (78, 1)] {
        let mut payload = timed_pvt(1_000);
        payload[offset] = value;
        let (times, fixes) = decode_pvt(&payload);
        assert_eq!(times, [expected]);
        assert_eq!(fixes, [Err(DriverError::NoFix)]);
    }
    for (offset, value) in [
        (24, 1_800_000_001i32),
        (28, 900_000_001),
        (60, -1),
        (64, 36_000_001),
    ] {
        let mut payload = timed_pvt(1_000);
        payload[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        let (times, fixes) = decode_pvt(&payload);
        assert_eq!(times, [expected]);
        assert_eq!(fixes, [Err(DriverError::InvalidData)]);
    }
}

#[test]
fn invalid_utc_does_not_reject_a_valid_position() {
    let check = |payload: &[u8]| {
        let (times, fixes) = decode_pvt(payload);
        assert!(times.is_empty());
        assert_eq!(fixes.len(), 1);
        assert_eq!(fixes[0].unwrap().receiver_utc_ms, None);
    };
    for flags in 0..7 {
        let mut payload = timed_pvt(1_000);
        payload[11] = flags;
        check(&payload);
    }
    for (year, month, day, hour, minute, second) in [
        (2025u16, 2, 29, 0, 0, 0),
        (2100, 2, 29, 0, 0, 0),
        (2026, 0, 1, 0, 0, 0),
        (2026, 13, 1, 0, 0, 0),
        (2026, 1, 0, 0, 0, 0),
        (2026, 1, 32, 0, 0, 0),
        (2026, 4, 31, 0, 0, 0),
        (2026, 1, 1, 24, 0, 0),
        (2026, 1, 1, 0, 60, 0),
        (2026, 1, 1, 23, 59, 60),
        (2026, 1, 1, 0, 0, 61),
    ] {
        let mut payload = timed_pvt(1_000);
        payload[4..6].copy_from_slice(&year.to_le_bytes());
        payload[6..11].copy_from_slice(&[month, day, hour, minute, second]);
        check(&payload);
    }
    // The old PVT instant helper accepted fractions outside the UBX range.
    for nano in [-1_000_000_001i32, 1_000_000_001, i32::MIN, i32::MAX] {
        let mut payload = timed_pvt(1_000);
        payload[16..20].copy_from_slice(&nano.to_le_bytes());
        check(&payload);
    }
}

#[test]
fn utc_normalizes_fractions_and_keeps_the_calendar_range() {
    // Independent Unix-second constants, including Gregorian century rules and
    // dates beyond the i64 Unix-nanosecond range used by the old navigation path.
    for (year, month, day, nano, seconds, nanoseconds) in [
        (1970u16, 1, 1, -1i32, -1i64, 999_999_999),
        (2026, 1, 1, -700_000, 1_767_225_599, 999_300_000),
        (2026, 1, 1, 123_456_789, 1_767_225_600, 123_456_789),
        (2026, 1, 1, -1_000_000_000, 1_767_225_599, 0),
        (2026, 1, 1, 1_000_000_000, 1_767_225_601, 0),
        (2000, 2, 29, 0, 951_782_400, 0),
        (2100, 3, 1, 0, 4_107_542_400, 0),
        (2263, 1, 1, 999_999_999, 9_246_182_400, 999_999_999),
        (2400, 2, 29, 0, 13_574_563_200, 0),
    ] {
        let mut payload = timed_pvt(1_000);
        payload[4..6].copy_from_slice(&year.to_le_bytes());
        payload[6..8].copy_from_slice(&[month, day]);
        payload[16..20].copy_from_slice(&nano.to_le_bytes());
        let (times, fixes) = decode_pvt(&payload);
        assert_eq!(times.len(), 1);
        assert_eq!(
            (times[0].unix_seconds, times[0].nanoseconds),
            (seconds, nanoseconds)
        );
        assert_eq!(
            fixes[0].unwrap().receiver_utc_ms,
            Some(seconds * 1_000 + i64::from(nanoseconds / 1_000_000))
        );
    }
}

#[test]
fn time_preserves_receiver_accuracy_and_checks_epoch_range() {
    for epoch in [0u32, 604_799_999] {
        for accuracy in [0u32, 1, u32::MAX] {
            let mut payload = timed_pvt(epoch);
            payload[12..16].copy_from_slice(&accuracy.to_le_bytes());
            let (times, _) = decode_pvt(&payload);
            assert_eq!(times.len(), 1);
            assert_eq!(times[0].epoch_ms, u64::from(epoch));
            assert_eq!(times[0].time_accuracy_ns, accuracy);
        }
    }
    for epoch in [604_800_000, u32::MAX] {
        let (times, fixes) = decode_pvt(&timed_pvt(epoch));
        assert!(times.is_empty());
        assert_eq!(fixes, [Err(DriverError::InvalidData)]);
    }
}

#[test]
fn time_requires_a_complete_checked_nav_pvt_frame() {
    let payload = timed_pvt(1_000);
    let wire = frame(1, 7, &payload);
    for split in 0..=wire.len() {
        let mut decoder = ubx::Decoder::default();
        let mut times = Vec::new();
        decoder.consume(&wire[..split], &mut |event| {
            if let ubx::Event::Time(time) = event {
                times.push(time);
            }
        });
        if split < wire.len() {
            assert!(times.is_empty());
        }
        decoder.consume(&wire[split..], &mut |event| {
            if let ubx::Event::Time(time) = event {
                times.push(time);
            }
        });
        assert_eq!(times.len(), 1);
    }
    let mut corrupt = wire;
    *corrupt.last_mut().unwrap() ^= 1;
    for wire in [
        corrupt,
        frame(1, 7, &payload[..91]),
        frame(1, 7, &payload[..84]),
    ] {
        ubx::Decoder::default().consume(&wire, &mut |event| {
            assert!(!matches!(event, ubx::Event::Time(_)));
        });
    }
}

#[test]
fn receiver_forwards_time_before_reporting_no_position_fix() {
    use peripheral::gnss::Receiver;

    let mut payload = timed_pvt(1_000);
    payload[20] = 0;
    let mut driver = Driver::new(Stream {
        input: frame(1, 7, &payload).into(),
        ..Stream::default()
    });
    let mut order = Vec::new();
    while !driver.io().input.is_empty() {
        driver
            .read_available(|event| match event {
                Ok(Report::Time(time)) => {
                    assert_eq!(time.unix_seconds, 1_767_225_600);
                    order.push("time");
                }
                Ok(Report::NoFix { epoch_ms: 1_000 }) => order.push("no fix"),
                _ => panic!("unexpected receiver report"),
            })
            .unwrap();
    }
    assert_eq!(order, ["time", "no fix"]);
}

#[test]
fn fragmented_nav_pvt_reports_epoch_coordinates_speed_and_heading_quality() {
    assert!(core::mem::size_of::<ubx::Decoder>() <= 240);
    let wire = frame(1, 7, &pvt(1000));
    for split in 0..=wire.len() {
        let mut decoder = ubx::Decoder::default();
        let mut reports = Vec::new();
        decoder.consume(&wire[..split], &mut |e| {
            if let ubx::Event::NavPvt(r) = e {
                reports.push(r.copied())
            }
        });
        decoder.consume(&wire[split..], &mut |e| {
            if let ubx::Event::NavPvt(r) = e {
                reports.push(r.copied())
            }
        });
        assert_eq!(reports.len(), 1);
        let report = reports[0].unwrap();
        assert_eq!(report.itow_ms, 1000);
        assert!((report.latitude_deg - 48.1173).abs() < 1e-7);
        assert!((report.longitude_deg + 11.5166667).abs() < 1e-7);
        assert!((report.speed_mps - 5.144).abs() < 1e-6);
        assert!((report.heading_rad.unwrap() - core::f32::consts::FRAC_PI_2).abs() < 1e-6);
        assert!(report.speed_accuracy_mps > 0.0 && report.heading_accuracy_rad > 0.0);
    }
    let mut still = pvt(2000);
    still[60..64].fill(0);
    let mut decoder = ubx::Decoder::default();
    let mut reports = Vec::new();
    decoder.consume(&frame(1, 7, &still), &mut |e| {
        if let ubx::Event::NavPvt(r) = e {
            reports.push(r.copied())
        }
    });
    assert_eq!(reports[0].unwrap().heading_rad, None);
}

#[test]
fn nav_pvt_preserves_ellipsoid_altitude_and_signed_ned_velocity_only_for_3d_fixes() {
    use peripheral::gnss::Receiver;

    for (fix_type, has_3d) in [(3, true), (2, false)] {
        let mut payload = pvt(1_000);
        payload[20] = fix_type;
        payload[32..36].copy_from_slice(&123_456_i32.to_le_bytes()); // Ellipsoid mm.
        payload[36..40].copy_from_slice(&87_654_i32.to_le_bytes()); // MSL mm, different.
        payload[48..52].copy_from_slice(&(-1_250_i32).to_le_bytes());
        payload[52..56].copy_from_slice(&2_500_i32.to_le_bytes());
        payload[56..60].copy_from_slice(&(-750_i32).to_le_bytes());
        let mut driver = Driver::new(Stream {
            input: frame(1, 7, &payload).into(),
            ..Stream::default()
        });
        let mut fix = None;
        while !driver.io().input.is_empty() {
            driver
                .read_available(|event| {
                    if let Ok(Report::Fix(value)) = event {
                        fix = Some(value);
                    }
                })
                .unwrap();
        }
        let fix = fix.expect("one checked navigation report");
        assert_eq!(fix.altitude_m, has_3d.then_some(123.456));
        assert_eq!(fix.velocity_ned_mps, has_3d.then_some([-1.25, 2.5, -0.75]));
    }
}

#[test]
fn satellite_framer_checks_shape_and_checksum_at_the_protocol_limit() {
    use crate::framing::{Event, Framer};

    let mut payload = [0; 8 + 255 * 12];
    payload[4] = 1;
    payload[5] = 255;
    for (id, block) in payload[8..].as_chunks_mut::<12>().0.iter_mut().enumerate() {
        block[0] = if id % 2 == 0 { 0 } else { 2 };
        block[1] = id as u8;
        block[2] = id as u8;
        block[8] = 4;
    }
    let valid = frame(1, 0x35, &payload);
    let mut corrupt = valid.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    payload[5] -= 1;
    let wrong_count = frame(1, 0x35, &payload);
    let mut parser = Framer::default();
    let mut errors = 0;
    let mut reports = 0;
    for byte in corrupt.into_iter().chain(wrong_count).chain(valid) {
        match parser.push(byte) {
            Some(Event::Invalid) => errors += 1,
            Some(Event::Satellites(
                _,
                peripheral::gnss::SatelliteReport {
                    status,
                    measured,
                    signals,
                    ..
                },
            )) => {
                use peripheral::gnss::Constellation;
                reports += 1;
                assert_eq!((status.visible, status.tracked), (255, 255));
                assert_eq!(status.mean_cn0_db_hz, Some(128));
                assert_eq!(measured, 254);
                assert_eq!(signals.len(), 24);
                let mut ids: Vec<_> = signals.iter().map(|signal| signal.id).collect();
                ids.sort_unstable();
                assert!(ids.into_iter().eq(231..=254));
                for signal in signals {
                    assert_eq!(signal.cn0_db_hz, signal.id);
                    assert_eq!(
                        signal.constellation,
                        if signal.id % 2 == 0 {
                            Constellation::Gps
                        } else {
                            Constellation::Galileo
                        }
                    );
                }
            }
            Some(Event::Frame(_)) => panic!("NAV-SAT must be reduced"),
            None => {}
        }
    }
    assert_eq!(errors, 2);
    assert_eq!(reports, 1);
}

#[test]
fn invalid_fix_values_and_bad_coordinates_are_rejected() {
    for (offset, value) in [(20, 0), (20, 1), (20, 5), (20, 0xff), (21, 0), (78, 1)] {
        let mut payload = pvt(1);
        payload[offset] = value;
        let mut decoder = ubx::Decoder::default();
        let mut reports = Vec::new();
        decoder.consume(&frame(1, 7, &payload), &mut |e| match e {
            ubx::Event::NavPvt(r) => reports.push(r.copied()),
            ubx::Event::NoFix(1) => reports.push(Err(DriverError::NoFix)),
            _ => {}
        });
        assert_eq!(reports, [Err(DriverError::NoFix)]);
    }
    for (offset, value) in [(24, 1_800_000_001i32), (28, 900_000_001), (64, 36_000_001)] {
        let mut payload = pvt(1);
        payload[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        let mut decoder = ubx::Decoder::default();
        let mut reports = Vec::new();
        decoder.consume(&frame(1, 7, &payload), &mut |e| {
            if let ubx::Event::NavPvt(r) = e {
                reports.push(r.copied())
            }
        });
        assert_eq!(reports, [Err(DriverError::InvalidData)]);
    }
}

#[test]
fn checksum_length_noise_resynchronize_and_poll_reads_once() {
    let mut stream = Stream::default();
    let mut bad = frame(1, 7, &pvt(1));
    *bad.last_mut().unwrap() ^= 1;
    stream.input.extend(bad);
    stream.input.extend([0xb5, 0x62, 1, 7, 0xff, 0xff]);
    stream.input.extend(frame(1, 7, &[0; 91]));
    stream.input.extend(b"$GNRMC,ignored*00\r\n");
    stream.input.extend(frame(1, 7, &pvt(2)));
    let mut driver = Driver::new(stream);
    let mut events = Vec::new();
    while !driver.io().input.is_empty() {
        driver.poll(|event| events.push(event)).unwrap();
    }
    assert_eq!(
        events
            .iter()
            .filter(|e| **e == Err(DriverError::InvalidData))
            .count(),
        3
    );
    assert_eq!(events.iter().filter(|e| e.is_ok()).count(), 1);
    driver
        .io_mut()
        .input
        .extend(std::iter::repeat_n(b'x', 1000));
    let before = driver.io().reads;
    driver.poll(|_| panic!("noise produced a report")).unwrap();
    assert_eq!(driver.io().reads - before, 1);
    assert_eq!(driver.io().input.len(), 989);
}

#[test]
fn ram_rate_query_set_ack_and_readback_use_partial_io() {
    let mut driver = Driver::new(Stream::default());
    assert_eq!(driver.query_nav_pvt_uart1_rate(deadline()).unwrap(), 7);
    driver
        .set_and_verify_nav_pvt_uart1_rate(1, deadline())
        .unwrap();
    assert_eq!(driver.io().rate, 1);
    assert_eq!(driver.io().commands, 3);
}

#[test]
fn ram_uart_baud_change_uses_u4_readback_without_waiting_for_old_speed_ack() {
    use peripheral::gnss::Receiver;
    let mut driver = Driver::new(Stream::default());
    assert_eq!(driver.uart_bootstrap_baud(), Some(38_400));
    assert_eq!(driver.query_uart_baud(deadline()).unwrap(), 38_400);
    driver.request_uart_baud(921_600, deadline()).unwrap();
    assert_eq!(driver.query_uart_baud(deadline()).unwrap(), 921_600);
    assert_eq!(driver.io().commands, 3);
}

#[test]
fn negative_ack_mismatch_and_silent_transactions_fail_by_deadline() {
    let mut driver = Driver::new(Stream {
        fault: Fault::Nak,
        ..Stream::default()
    });
    assert_eq!(
        driver.set_nav_pvt_uart1_rate(1, deadline()),
        Err(DriverError::InvalidData)
    );
    let mut driver = Driver::new(Stream {
        fault: Fault::WrongReadback,
        ..Stream::default()
    });
    assert_eq!(
        driver.set_and_verify_nav_pvt_uart1_rate(1, deadline()),
        Err(DriverError::InvalidData)
    );
    let mut driver = Driver::new(Stream {
        fault: Fault::Silent,
        ..Stream::default()
    });
    let before = Instant::now();
    assert_eq!(
        driver.query_nav_pvt_uart1_rate(before + Duration::from_millis(5)),
        Err(DriverError::Timeout)
    );
    assert!(before.elapsed() < Duration::from_millis(100));
}

#[test]
fn malformed_or_unrequested_configuration_values_are_not_accepted() {
    for payload in [
        std::vec![1, 0, 0, 0, 7, 0, 0x91, 0x20],
        std::vec![1, 0, 0, 0, 1, 0, 0x74, 0x10, 2],
        std::vec![1, 0, 0, 0, 1, 0, 0x21, 0x30, 1],
    ] {
        let mut decoder = ubx::Decoder::default();
        let mut accepted = false;
        decoder.consume(&frame(6, 0x8b, &payload), &mut |e| {
            accepted |= matches!(e, ubx::Event::Rate(..))
        });
        assert!(!accepted);
    }
}

#[test]
fn decoder_reset_discards_a_partial_frame() {
    let wire = frame(1, 7, &pvt(1));
    let mut driver = Driver::new(Stream::default());
    driver.decoder.consume(&wire[..20], &mut |_| {});
    driver.reset_decoder();
    driver.io_mut().input.extend(&wire[20..]);
    let mut reports = Vec::new();
    while !driver.io().input.is_empty() {
        driver.poll(|event| reports.push(event)).unwrap();
    }
    assert!(reports.is_empty());
}

#[test]
fn duplicate_device_epochs_are_passed_to_the_hal_for_deduplication() {
    let wire = frame(1, 7, &pvt(42));
    let mut stream = Stream::default();
    stream.input.extend(&wire);
    stream.input.extend(&wire);
    let mut driver = Driver::new(stream);
    let mut reports = Vec::new();
    while !driver.io().input.is_empty() {
        driver
            .poll(|event| {
                if let Ok(report) = event {
                    reports.push(report.itow_ms);
                }
            })
            .unwrap();
    }
    assert_eq!(reports, [42, 42]);
}
