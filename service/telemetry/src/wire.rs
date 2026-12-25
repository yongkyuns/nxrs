//! Transport-independent snapshots.
use crate::{Position, Reading, Snapshot, reading_status};
use maps::Key;
use std::fmt::{self, Write};
use std::io;
use text::{FixedDecimal, Text};

// JSON numbers retain the reading's f32 precision. Use a stack buffer so
// packet encoding doesn't link the general-purpose float formatting path.
struct JsonReading(f32);

impl fmt::Display for JsonReading {
    #[inline(never)]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.0.is_finite() {
            return Err(fmt::Error);
        }
        f.write_str(ryu::Buffer::new().format_finite(self.0))
    }
}

fn utc_json(out: &mut dyn Write, utc_ms: Option<i64>) -> fmt::Result {
    match utc_ms {
        Some(utc_ms) => write!(out, ",\"utc_ms\":{utc_ms}"),
        None => out.write_str(",\"utc_ms\":null"),
    }
}

fn imu_json(
    out: &mut impl Write,
    reading: Reading<imu::ImuSample>,
    utc_ms: Option<i64>,
    extended_time: bool,
) -> fmt::Result {
    write!(out, "{{\"state\":\"{}\"", reading_status(&reading))?;
    if let Reading::Live(sample) = reading {
        let [ax, ay, az] = sample.accel_mps2.map(JsonReading);
        let [gx, gy, gz] = sample.gyro_rps.map(JsonReading);
        write!(
            out,
            ",\"seq\":{},\"interval_us\":{},\"accel_mps2\":[{ax},{ay},{az}],\"gyro_rps\":[{gx},{gy},{gz}]",
            sample.sequence, sample.sample_interval_us,
        )?;
        timestamp_json(
            out,
            sample.timestamp_us,
            sample.is_capture_time,
            extended_time,
        )?;
        utc_json(out, utc_ms)?;
    }
    out.write_char('}')
}

fn gnss_json(
    out: &mut dyn Write,
    reading: Reading<gnss::GnssFix>,
    utc_ms: Option<i64>,
    extended_time: bool,
) -> fmt::Result {
    write!(out, "{{\"state\":\"{}\"", reading_status(&reading))?;
    if let Reading::Live(fix) = reading {
        if !fix.latitude_deg.is_finite() || !fix.longitude_deg.is_finite() {
            return Err(fmt::Error);
        }
        write!(
            out,
            ",\"seq\":{},\"lat_deg\":{:.7},\"lon_deg\":{:.7},\"speed_mps\":{}",
            fix.sequence,
            FixedDecimal(fix.latitude_deg),
            FixedDecimal(fix.longitude_deg),
            JsonReading(fix.speed_mps),
        )?;
        timestamp_json(out, fix.timestamp_us, fix.is_capture_time, extended_time)?;
        utc_json(out, utc_ms)?;
    }
    out.write_char('}')
}

fn timestamp_json(
    out: &mut dyn Write,
    time_us: u64,
    is_capture_time: bool,
    extended_time: bool,
) -> fmt::Result {
    write!(out, ",\"received_ms\":{}", time_us / 1_000)?;
    if extended_time {
        let source = if is_capture_time {
            "capture"
        } else {
            "reception"
        };
        write!(
            out,
            ",\"timestamp_us\":{time_us},\"time_source\":\"{source}\""
        )?;
    }
    Ok(())
}

const MAX_POSITION: usize = ",\"position\":{\"timestamp_us\":18446744073709551615,\"lat_deg\":-90.0000000,\"lon_deg\":-180.0000000,\"imu\":2}".len();

fn valid_position(position: &Position) -> bool {
    (-90.0..=90.0).contains(&position.latitude_deg)
        && (-180.0..=180.0).contains(&position.longitude_deg)
        && (1..=2).contains(&position.imu)
}

fn position_json(out: &mut Text<768>, position: Position, reserved: usize) -> fmt::Result {
    write!(
        out,
        "{{\"timestamp_us\":{},\"lat_deg\":{:.7},\"lon_deg\":{:.7},\"imu\":{}",
        position.timestamp_us,
        FixedDecimal(position.latitude_deg),
        FixedDecimal(position.longitude_deg),
        position.imu
    )?;
    // Heading remains optional when the dashboard is nearly full.
    const MAX_HEADING: usize = ",\"heading_deg\":359".len();
    if let Some(heading) = position
        .heading_deg
        .filter(|heading| *heading < 360 && out.bytes().len() + MAX_HEADING + 1 + reserved <= 768)
    {
        write!(out, ",\"heading_deg\":{heading}")?;
    }
    out.write_char('}')
}

#[cfg(feature = "ble")]
pub(crate) fn position_frame(position: Option<Position>) -> io::Result<Text<768>> {
    let mut frame = Text::<768>::new();
    let result = (|| -> fmt::Result {
        frame.write_str("{\"v\":1,\"kind\":\"position\",\"position\":")?;
        match position.filter(valid_position) {
            Some(position) => position_json(&mut frame, position, 2)?,
            None => frame.write_str("null")?,
        }
        frame.write_str("}\n")
    })();
    result.map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(frame)
}

#[derive(Clone, Copy)]
#[cfg_attr(not(any(feature = "ble", test)), allow(dead_code))]
enum PositionAdvertisement {
    None,
    Legacy,
    Notification,
    NotificationAfterPosition,
}

fn encode(
    out: &mut Text<768>,
    snapshot: &Snapshot,
    scales: Option<[Option<[u32; 2]>; 2]>,
    tile: Option<Key>,
    extended_time: bool,
    relay: bool,
    position: (Option<Position>, PositionAdvertisement),
) -> fmt::Result {
    out.write_str("{\"v\":1,")?;
    if relay {
        out.write_str("\"relay\":1,")?;
    }
    if let Some(scales) = scales {
        // Legacy clients still request v2. The array advertises v3, with
        // null for each source that requires the float payload.
        out.write_str("\"export_version\":4,\"imu_scale_bits\":[")?;
        for (index, scale) in scales.into_iter().enumerate() {
            if index != 0 {
                out.write_char(',')?;
            }
            match scale {
                Some([accel, gyro]) => write!(out, "[{accel},{gyro}]")?,
                None => out.write_str("null")?,
            }
        }
        out.write_str("],")?;
    }
    let utc = |time| snapshot.clock.and_then(|anchor| anchor.utc_ms(time));
    out.write_str("\"imu\":[")?;
    for (index, reading) in snapshot.imu.into_iter().enumerate() {
        if index != 0 {
            out.write_char(',')?;
        }
        let absolute = match reading {
            Reading::Live(sample) => utc(sample.timestamp_us / 1_000),
            _ => None,
        };
        imu_json(out, reading, absolute, extended_time)?;
    }
    out.write_str("],\"gnss\":")?;
    let absolute = match snapshot.gnss {
        Reading::Live(fix) => utc(fix.timestamp_us / 1_000),
        _ => None,
    };
    gnss_json(out, snapshot.gnss, absolute, extended_time)?;
    if let Some(key) = tile {
        write!(out, ",\"tile\":[{},{},{}]", key.zoom.level(), key.x, key.y)?;
    }
    const SYSLOG_END: &str = ",\"syslog_version\":1}\n";
    let end = if scales.is_some() && out.bytes().len() + SYSLOG_END.len() <= 768 {
        SYSLOG_END
    } else {
        "}\n"
    };
    // Both transports advertise their own compatible position delivery mode.
    let (position, advertisement) = position;
    let position = position.filter(valid_position);
    let capability = match advertisement {
        PositionAdvertisement::None => "",
        PositionAdvertisement::Legacy => ",\"position_stream\":10",
        PositionAdvertisement::Notification | PositionAdvertisement::NotificationAfterPosition => {
            ",\"position_version\":1"
        }
    };
    let after_position = matches!(
        advertisement,
        PositionAdvertisement::NotificationAfterPosition
    );
    if !after_position && out.bytes().len() + capability.len() + end.len() <= 768 {
        out.write_str(capability)?;
    }
    if let Some(position) = position.filter(|_| out.bytes().len() + MAX_POSITION + end.len() <= 768)
    {
        out.write_str(",\"position\":")?;
        position_json(out, position, end.len())?;
    }
    if after_position && out.bytes().len() + capability.len() + end.len() <= 768 {
        out.write_str(capability)?;
    }
    const TEMPERATURE: &str = ",\"temperature_version\":1";
    if scales.is_some() && out.bytes().len() + TEMPERATURE.len() + end.len() <= 768 {
        out.write_str(TEMPERATURE)?;
    }
    out.write_str(end)
}

/// Fixed-width, separately negotiated navigation update. A zero IMU number
/// means unavailable; all remaining bytes in that frame are zero.
pub const POSITION_FRAME_BYTES: usize = 29;

pub fn binary_position_frame(position: Option<Position>) -> [u8; POSITION_FRAME_BYTES] {
    let mut frame = [0; POSITION_FRAME_BYTES];
    frame[0] = 0xa7;
    frame[1] = 1;
    if let Some(position) = position.filter(valid_position) {
        frame[2] = position.imu;
        frame[3..11].copy_from_slice(&position.timestamp_us.to_le_bytes());
        frame[11..19].copy_from_slice(&position.latitude_deg.to_le_bytes());
        frame[19..27].copy_from_slice(&position.longitude_deg.to_le_bytes());
        let heading = position
            .heading_deg
            .filter(|heading| *heading < 360)
            .unwrap_or(u16::MAX);
        frame[27..29].copy_from_slice(&heading.to_le_bytes());
    }
    frame
}

fn build(
    snapshot: &Snapshot,
    scales: Option<[Option<[u32; 2]>; 2]>,
    tile: Option<Key>,
    extended_time: bool,
    relay: bool,
    position: Option<Position>,
    advertisement: PositionAdvertisement,
) -> io::Result<Text<768>> {
    let mut frame = Text::<768>::new();
    encode(
        &mut frame,
        snapshot,
        scales,
        tile,
        extended_time,
        relay,
        (position, advertisement),
    )
    .map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(frame)
}

pub const CELLULAR_FRAME_BYTES: usize = 288;

/// Maximum raw diagnostic bytes admitted by one telemetry frame. A chunk is
/// part of a best-effort byte stream, not necessarily a complete UTF-8 record.
pub const SYSLOG_CHUNK_BYTES: usize = 96;

/// Read once after transport admission and encode arbitrary native log bytes.
/// `sequence` identifies admitted telemetry chunks; it cannot count RAM-log
/// overruns. `lost: null` deliberately makes no lossless-retention claim.
pub(crate) fn syslog_frame<const N: usize>(
    sequence: u64,
    read: impl FnOnce(&mut [u8]) -> io::Result<usize>,
) -> io::Result<Option<Text<N>>> {
    let mut bytes = [0; SYSLOG_CHUNK_BYTES];
    let count = match read(&mut bytes) {
        Ok(0) => return Ok(None),
        Ok(count) if count <= bytes.len() => count,
        Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let mut frame = Text::new();
    let mut encode = || -> fmt::Result {
        write!(
            frame,
            "{{\"v\":1,\"kind\":\"syslog\",\"seq\":{sequence},\"lost\":null,\"hex\":\""
        )?;
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for &byte in &bytes[..count] {
            frame.write_char(char::from(HEX[usize::from(byte >> 4)]))?;
            frame.write_char(char::from(HEX[usize::from(byte & 15)]))?;
        }
        frame.write_str("\"}\n")
    };
    encode().map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(Some(frame))
}

pub fn cellular_frame(snapshot: &Snapshot) -> io::Result<Text<CELLULAR_FRAME_BYTES>> {
    let [first, second] = snapshot.imu.each_ref().map(reading_status);
    let utc = match snapshot.gnss {
        Reading::Live(fix) => snapshot
            .clock
            .and_then(|anchor| anchor.utc_ms(fix.timestamp_us / 1_000)),
        _ => None,
    };
    let mut frame = Text::new();
    write!(
        frame,
        "{{\"v\":1,\"kind\":\"summary\",\"imu\":[\"{first}\",\"{second}\"],\"imu1_received_ms\":"
    )
    .and_then(|()| match snapshot.imu[0] {
        Reading::Live(sample) => write!(frame, "{}", sample.timestamp_us / 1_000),
        _ => frame.write_str("null"),
    })
    .and_then(|()| frame.write_str(",\"gnss\":"))
    .and_then(|()| gnss_json(&mut frame, snapshot.gnss, utc, false))
    .and_then(|()| frame.write_str("}\n"))
    .map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(frame)
}

pub fn frame(snapshot: &Snapshot) -> io::Result<Text<768>> {
    build(
        snapshot,
        None,
        None,
        true,
        false,
        None,
        PositionAdvertisement::None,
    )
}

pub fn ble_frame(snapshot: &Snapshot, tile: Option<Key>) -> io::Result<Text<768>> {
    build(
        snapshot,
        None,
        tile,
        false,
        false,
        None,
        PositionAdvertisement::None,
    )
}

pub(crate) fn ble_frame_with_position(
    snapshot: &Snapshot,
    tile: Option<Key>,
    position: Option<Position>,
    position_stream: bool,
) -> io::Result<Text<768>> {
    build(
        snapshot,
        None,
        tile,
        false,
        false,
        position,
        if position_stream {
            PositionAdvertisement::Legacy
        } else {
            PositionAdvertisement::None
        },
    )
}

pub fn export_frame(
    snapshot: &Snapshot,
    scales: [Option<[u32; 2]>; 2],
    tile: Option<Key>,
) -> io::Result<Text<768>> {
    build(
        snapshot,
        Some(scales),
        tile,
        false,
        false,
        None,
        PositionAdvertisement::None,
    )
}

pub fn write_usb(output: &mut impl io::Write, snapshot: &Snapshot) -> io::Result<()> {
    output.write_all(frame(snapshot)?.bytes())?;
    output.flush()
}

#[cfg(feature = "ble")]
pub(crate) fn export_frame_with_relay(
    snapshot: &Snapshot,
    scales: [Option<[u32; 2]>; 2],
    tile: Option<Key>,
    position: Option<Position>,
    negotiating: bool,
) -> io::Result<Text<768>> {
    build(
        snapshot,
        Some(scales),
        tile,
        false,
        true,
        position,
        if negotiating {
            PositionAdvertisement::Notification
        } else {
            PositionAdvertisement::NotificationAfterPosition
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syslog_chunks_preserve_arbitrary_bytes_and_report_unknown_native_loss() {
        let frame = syslog_frame::<CELLULAR_FRAME_BYTES>(u64::MAX, |bytes| {
            assert_eq!(bytes.len(), 96);
            bytes[..6].copy_from_slice(&[0, 0xff, b'\n', b'"', b'\\', 0xc3]);
            Ok(6)
        })
        .unwrap()
        .unwrap();
        assert_eq!(frame.bytes(), b"{\"v\":1,\"kind\":\"syslog\",\"seq\":18446744073709551615,\"lost\":null,\"hex\":\"00ff0a225cc3\"}\n");
        let full = syslog_frame::<CELLULAR_FRAME_BYTES>(u64::MAX, |bytes| {
            bytes.fill(0xff);
            Ok(bytes.len())
        })
        .unwrap()
        .unwrap();
        assert!(full.bytes().len() <= CELLULAR_FRAME_BYTES);
        assert_eq!(full.bytes().len(), frame.bytes().len() + 2 * (96 - 6));
    }

    #[test]
    fn syslog_empty_interrupted_and_hard_read_failure_are_distinct() {
        assert!(syslog_frame::<288>(0, |_| Ok(0)).unwrap().is_none());
        for kind in [io::ErrorKind::WouldBlock, io::ErrorKind::Interrupted] {
            assert!(
                syslog_frame::<288>(0, |_| Err(kind.into()))
                    .unwrap()
                    .is_none()
            );
        }
        let cause = syslog_frame::<288>(0, |_| Err(io::Error::from_raw_os_error(5)))
            .err()
            .unwrap();
        assert_eq!(cause.raw_os_error(), Some(5));
        assert_eq!(
            syslog_frame::<288>(0, |_| Ok(97)).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn json_readings_round_trip_and_reject_nonfinite_values() {
        for value in [
            -f32::MAX,
            -0.0,
            f32::from_bits(1),
            f32::MIN_POSITIVE,
            1.000_000_1,
            f32::MAX,
        ] {
            let mut out = Text::<24>::new();
            write!(out, "{}", JsonReading(value)).unwrap();
            let json = std::str::from_utf8(out.bytes()).unwrap();
            assert_eq!(json.parse::<f32>().unwrap().to_bits(), value.to_bits());
        }
        let mut out = Text::<24>::new();
        assert!(write!(out, "{}", JsonReading(f32::NAN)).is_err());
        assert!(write!(out, "{}", JsonReading(f32::INFINITY)).is_err());
    }

    #[test]
    fn cellular_summary_is_bounded_and_contains_no_raw_imu_data() {
        let sample = Snapshot {
            imu: [
                Reading::Live(imu::ImuSample {
                    sequence: u64::MAX,
                    timestamp_us: u64::MAX,
                    is_capture_time: true,
                    sample_interval_us: 10_000,
                    accel_mps2: [1.0; 3],
                    gyro_rps: [2.0; 3],
                }),
                Reading::Fault,
            ],
            gnss: Reading::Live(gnss::GnssFix {
                sequence: u64::MAX,
                timestamp_us: u64::MAX,
                is_capture_time: true,
                receiver_utc_ms: None,
                latitude_deg: -90.0,
                longitude_deg: -180.0,
                altitude_m: None,
                velocity_ned_mps: None,
                speed_mps: f32::MAX,
                course_rad: None,
                quality: None,
            }),
            clock: crate::clock::ClockAnchor::new(u64::MAX / 1_000, -1),
        };
        let frame = cellular_frame(&sample).unwrap();
        let line = std::str::from_utf8(frame.bytes()).unwrap();
        assert!(line.starts_with("{\"v\":1,\"kind\":\"summary\",\"imu\":[\"live\",\"fault\"],"));
        assert!(line.contains("\"imu1_received_ms\":18446744073709551"));
        assert!(line.contains("\"lat_deg\":-90.0000000,\"lon_deg\":-180.0000000"));
        assert!(line.contains("\"utc_ms\":-1"));
        assert!(!line.contains("timestamp_us"));
        assert!(!line.contains("time_source"));
        assert!(!line.contains("accel_mps2"));
        assert!(!line.contains("gyro_rps"));
        assert!(line.ends_with("}}\n"));
    }

    #[test]
    fn wire_preserves_sensor_order_and_omits_unavailable_coordinates() {
        let snapshot = Snapshot {
            imu: [Reading::Fault, Reading::Waiting],
            gnss: Reading::Stale,
            clock: None,
        };
        assert_eq!(
            frame(&snapshot).unwrap().bytes(),
            b"{\"v\":1,\"imu\":[{\"state\":\"fault\"},{\"state\":\"waiting\"}],\"gnss\":{\"state\":\"stale\"}}\n",
        );
    }

    #[test]
    fn usb_reports_capture_time_and_ble_export_fits_the_legacy_frame() {
        let sample = imu::ImuSample {
            sequence: 12_008,
            timestamp_us: 120_014_500,
            is_capture_time: true,
            sample_interval_us: 10_000,
            accel_mps2: [-9.81234, -0.12345, -1.23456],
            gyro_rps: [-0.00123, -0.04567, -0.08901],
        };
        let snapshot = Snapshot {
            imu: [Reading::Live(sample); 2],
            gnss: Reading::Live(gnss::GnssFix {
                sequence: 240,
                timestamp_us: 120_013_000,
                is_capture_time: true,
                receiver_utc_ms: None,
                latitude_deg: -45.1234567,
                longitude_deg: -76.1234567,
                altitude_m: None,
                velocity_ned_mps: None,
                speed_mps: 1.23456,
                course_rad: None,
                quality: None,
            }),
            clock: crate::clock::ClockAnchor::new(100_000, 1_767_225_600_000),
        };
        let usb = frame(&snapshot).unwrap();
        let json = std::str::from_utf8(usb.bytes()).unwrap();
        assert!(json.contains(
            "\"received_ms\":120014,\"timestamp_us\":120014500,\"time_source\":\"capture\""
        ));
        let tile = Key {
            zoom: Default::default(),
            x: 123_456,
            y: 234_567,
        };
        let ble =
            export_frame(&snapshot, [Some([0x3c23_d70a, 0x3c23_d70a]); 2], Some(tile)).unwrap();
        let json = std::str::from_utf8(ble.bytes()).unwrap();
        assert!(json.contains("\"syslog_version\":1}"));
        assert!(json.contains("\"temperature_version\":1"));
        assert!(json.contains("\"tile\":[18,123456,234567]"));
        assert!(json.contains("\"received_ms\":120014"));
        assert!(!json.contains("time_source"));
        let navigation = build(
            &snapshot,
            Some([Some([0x3c23_d70a; 2]); 2]),
            None,
            false,
            true,
            None,
            PositionAdvertisement::Notification,
        )
        .unwrap();
        let json = std::str::from_utf8(navigation.bytes()).unwrap();
        assert!(json.contains("\"position_version\":1"));
        assert!(json.contains("\"syslog_version\":1"));
        let legacy_navigation = build(
            &snapshot,
            Some([Some([0x3c23_d70a; 2]); 2]),
            Some(tile),
            false,
            true,
            Some(Position {
                timestamp_us: 120_000_000,
                latitude_deg: -45.1,
                longitude_deg: -76.1,
                imu: 1,
                heading_deg: Some(270),
            }),
            PositionAdvertisement::NotificationAfterPosition,
        )
        .unwrap();
        let json = std::str::from_utf8(legacy_navigation.bytes()).unwrap();
        assert!(json.contains("\"syslog_version\":1"));
        assert!(json.contains("\"heading_deg\":270"));
    }

    #[test]
    fn qualified_position_is_distinct_from_raw_gnss_and_invalid_values_are_omitted() {
        let snapshot = Snapshot {
            imu: [Reading::Waiting; 2],
            gnss: Reading::Stale,
            clock: None,
        };
        let position = Position {
            timestamp_us: u64::MAX,
            latitude_deg: -90.0,
            longitude_deg: -180.0,
            imu: 2,
            heading_deg: None,
        };
        let frame = ble_frame_with_position(&snapshot, None, Some(position), false).unwrap();
        let line = std::str::from_utf8(frame.bytes()).unwrap();
        assert!(line.contains("\"gnss\":{\"state\":\"stale\"}"));
        let heading = Position {
            heading_deg: Some(359),
            ..position
        };
        let with_heading = ble_frame_with_position(&snapshot, None, Some(heading), false).unwrap();
        assert!(
            std::str::from_utf8(with_heading.bytes())
                .unwrap()
                .contains("\"heading_deg\":359")
        );
        let invalid_heading = Position {
            heading_deg: Some(360),
            ..position
        };
        assert_eq!(
            ble_frame_with_position(&snapshot, None, Some(invalid_heading), false)
                .unwrap()
                .bytes(),
            frame.bytes()
        );

        assert!(line.ends_with(",\"position\":{\"timestamp_us\":18446744073709551615,\"lat_deg\":-90.0000000,\"lon_deg\":-180.0000000,\"imu\":2}}\n"));
        let prefix = " ".repeat(768 - frame.bytes().len());
        let mut limited = Text::<768>::new();
        limited.write_str(&prefix).unwrap();
        encode(
            &mut limited,
            &snapshot,
            None,
            None,
            false,
            false,
            (Some(heading), PositionAdvertisement::None),
        )
        .unwrap();
        assert_eq!(&limited.bytes()[prefix.len()..], frame.bytes());
        let legacy = ble_frame(&snapshot, None).unwrap();
        for invalid in [
            Position {
                latitude_deg: f64::NAN,
                ..position
            },
            Position {
                longitude_deg: 180.1,
                ..position
            },
            Position { imu: 0, ..position },
        ] {
            assert_eq!(
                ble_frame_with_position(&snapshot, None, Some(invalid), false)
                    .unwrap()
                    .bytes(),
                legacy.bytes(),
            );
        }
    }

    #[cfg(feature = "ble")]
    #[test]
    fn compact_position_stream_is_opt_in_and_bounded() {
        let snapshot = Snapshot {
            imu: [Reading::Waiting; 2],
            gnss: Reading::Waiting,
            clock: None,
        };
        let position = Position {
            timestamp_us: 123_000,
            latitude_deg: 43.4,
            longitude_deg: -79.7,
            imu: 1,
            heading_deg: None,
        };
        let notification =
            export_frame_with_relay(&snapshot, [None; 2], None, Some(position), true).unwrap();
        let line = std::str::from_utf8(notification.bytes()).unwrap();
        assert!(line.contains("\"position_version\":1"));
        assert!(line.contains("\"position\":{\"timestamp_us\":123000"));
        let initial = export_frame_with_relay(&snapshot, [None; 2], None, None, true).unwrap();
        let mut limited = Text::<768>::new();
        limited
            .write_str(&" ".repeat(768 - initial.bytes().len()))
            .unwrap();
        encode(
            &mut limited,
            &snapshot,
            Some([None; 2]),
            None,
            false,
            true,
            (Some(position), PositionAdvertisement::Notification),
        )
        .unwrap();
        assert_eq!(limited.bytes().len(), 768);
        let line = std::str::from_utf8(limited.bytes()).unwrap();
        assert!(line.contains("\"position_version\":1"));
        assert!(!line.contains("\"position\":"));
        let frame = ble_frame_with_position(&snapshot, None, None, true).unwrap();
        assert!(
            std::str::from_utf8(frame.bytes())
                .unwrap()
                .contains("\"position_stream\":10")
        );
        assert!(
            !std::str::from_utf8(ble_frame(&snapshot, None).unwrap().bytes())
                .unwrap()
                .contains("position_stream")
        );
        // A full summary can advertise the subscription even when the optional
        // position itself would exceed the frame limit.
        let mut limited = Text::<768>::new();
        let empty = ble_frame(&snapshot, None).unwrap();
        limited
            .write_str(&" ".repeat(768 - empty.bytes().len() - ",\"position_stream\":10".len()))
            .unwrap();
        encode(
            &mut limited,
            &snapshot,
            None,
            None,
            false,
            false,
            (Some(position), PositionAdvertisement::Legacy),
        )
        .unwrap();
        assert_eq!(limited.bytes().len(), 768);
        let line = std::str::from_utf8(limited.bytes()).unwrap();
        assert!(line.contains("\"position_stream\":10"));
        assert!(!line.contains("\"position\":"));
        assert_eq!(position_frame(Some(position)).unwrap().bytes(),
            b"{\"v\":1,\"kind\":\"position\",\"position\":{\"timestamp_us\":123000,\"lat_deg\":43.4000000,\"lon_deg\":-79.7000000,\"imu\":1}}\n");
        assert_eq!(
            position_frame(None).unwrap().bytes(),
            b"{\"v\":1,\"kind\":\"position\",\"position\":null}\n"
        );
        assert_eq!(
            position_frame(Some(Position { imu: 0, ..position }))
                .unwrap()
                .bytes(),
            position_frame(None).unwrap().bytes()
        );
    }

    #[test]
    fn optional_syslog_advertisement_does_not_break_a_nearly_full_summary() {
        let sample = imu::ImuSample {
            sequence: u64::MAX,
            timestamp_us: u64::MAX,
            is_capture_time: true,
            sample_interval_us: u32::MAX,
            accel_mps2: [0.0; 3],
            gyro_rps: [0.0; 3],
        };
        let snapshot = Snapshot {
            imu: [Reading::Live(sample); 2],
            gnss: Reading::Live(gnss::GnssFix {
                sequence: u64::MAX,
                timestamp_us: u64::MAX,
                is_capture_time: true,
                receiver_utc_ms: None,
                latitude_deg: -90.0,
                longitude_deg: -180.0,
                altitude_m: None,
                velocity_ned_mps: None,
                speed_mps: f32::MAX,
                course_rad: None,
                quality: None,
            }),
            clock: crate::clock::ClockAnchor::new(0, i64::MIN),
        };
        let scales = [Some([f32::MAX.to_bits(); 2]); 2];
        let tile = Key::new(Default::default(), 262_143, 262_143).unwrap();
        let frame = export_frame(&snapshot, scales, Some(tile)).unwrap();
        let line = std::str::from_utf8(frame.bytes()).unwrap();
        let position = Position {
            timestamp_us: u64::MAX,
            latitude_deg: -90.0,
            longitude_deg: -180.0,
            imu: 2,
            heading_deg: None,
        };
        // At exactly 768 bytes the existing tile and syslog metadata must
        // survive unchanged, even when a valid position is available.
        let exact = " ".repeat(768 - line.len());
        let mut limited = Text::<768>::new();
        limited.write_str(&exact).unwrap();
        encode(
            &mut limited,
            &snapshot,
            Some(scales),
            Some(tile),
            false,
            false,
            (Some(position), PositionAdvertisement::None),
        )
        .unwrap();
        assert_eq!(limited.bytes().len(), 768);
        assert_eq!(&limited.bytes()[exact.len()..], frame.bytes());

        let body = line.strip_suffix(",\"syslog_version\":1}\n").unwrap();
        let body = body
            .strip_suffix(",\"temperature_version\":1")
            .unwrap_or(body);
        let prefix = " ".repeat(768 - body.len() - 2);
        let mut limited = Text::<768>::new();
        limited.write_str(&prefix).unwrap();
        encode(
            &mut limited,
            &snapshot,
            Some(scales),
            Some(tile),
            false,
            false,
            (Some(position), PositionAdvertisement::None),
        )
        .unwrap();
        let line = std::str::from_utf8(&limited.bytes()[prefix.len()..]).unwrap();
        assert_eq!(line, format!("{body}}}\n"));
    }
}
