//! A collector consumer supplies its own byte stream and scheduling owner.
use navigation::telemetry::{collector::Reports, Reading, Snapshot};
use std::io::{self, Write};
use std::time::{Duration, Instant};

fn json_log_frame(
    sequence: u64,
    read: impl FnOnce(&mut [u8]) -> std::io::Result<usize>,
) -> std::io::Result<Option<navigation::telemetry::wire::Frame<288>>> {
    logging::wire::syslog_frame(sequence, read)
        .map(|frame| frame.map(navigation::telemetry::wire::Frame::Text))
}

#[test]
fn report_admission_rejects_invalid_intervals_before_requesting_a_stream() {
    let now = Instant::now();
    for interval in [Duration::ZERO, Duration::MAX] {
        assert_eq!(
            Reports::new(interval, now).err().unwrap().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    assert!(Reports::new(telemetry::collector::MAX_REPORT_INTERVAL, now).is_ok());
}

fn snapshot(sequence: u64) -> Snapshot {
    Snapshot::from(navigation::observations::Snapshot {
        imu: [Reading::Live(imu::ImuSample {
            sequence,
            timestamp_us: sequence * 1_000,
            is_capture_time: true,
            sample_interval_us: 10_000,
            accel_mps2: [0.0; 3],
            gyro_rps: [0.0; 3],
        })],
        gnss: None,
    })
}

struct BrokenStream(Vec<u8>);

impl Write for BrokenStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if !self.0.is_empty() {
            return Err(io::ErrorKind::ConnectionReset.into());
        }
        let count = bytes.len().min(7);
        self.0.extend_from_slice(&bytes[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        panic!("the connection must fail before its first frame is complete")
    }
}

#[test]
fn interrupted_connection_spends_its_interval_and_recovery_skips_missed_periods() {
    let now = Instant::now();
    let interval = Duration::from_secs(60);
    let mut reports = Reports::new(interval, now).unwrap();
    let mut broken = BrokenStream(Vec::new());
    let first = snapshot(10);
    let expected = navigation::telemetry::wire::cellular_frame(&first).unwrap();
    assert!(!reports.service(&mut broken, now, || first).unwrap());
    assert_eq!(broken.0, expected.bytes()[..7]);
    assert_eq!(
        reports
            .service(&mut broken, now + Duration::from_millis(10), || {
                panic!("a partial frame must not resample")
            })
            .unwrap_err()
            .kind(),
        io::ErrorKind::ConnectionReset
    );

    reports.reset_stream();
    let mut replacement = Vec::new();
    assert!(!reports
        .service(&mut replacement, now + Duration::from_secs(59), || {
            panic!("reconnection must not renew the reporting allowance")
        })
        .unwrap());
    assert!(replacement.is_empty());

    let resumed = now + 3 * interval;
    let current = snapshot(99);
    let current_frame = navigation::telemetry::wire::cellular_frame(&current).unwrap();
    assert!(reports
        .service(&mut replacement, resumed, || current)
        .unwrap());
    assert_eq!(replacement, current_frame.bytes());
    for instant in [resumed, resumed + interval - Duration::from_millis(1)] {
        assert!(!reports
            .service(&mut replacement, instant, || {
                panic!("missed periods must not produce a catch-up burst")
            })
            .unwrap());
    }
    assert!(reports
        .service(&mut replacement, resumed + interval, || current)
        .unwrap());
    assert_eq!(replacement.len(), 2 * current_frame.bytes().len());
    assert_eq!(
        &replacement[current_frame.bytes().len()..],
        current_frame.bytes()
    );
}

struct ShortWrites {
    bytes: Vec<u8>,
    limit: usize,
    blocked_flushes: usize,
}

impl Write for ShortWrites {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = self.limit.min(bytes.len());
        self.bytes.extend_from_slice(&bytes[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.blocked_flushes > 0 {
            self.blocked_flushes -= 1;
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(())
    }
}

#[test]
fn partial_writes_and_flush_backpressure_complete_one_snapshot_before_resampling() {
    let start = Instant::now();
    let mut reports = Reports::new(Duration::from_millis(1), start).unwrap();
    let first = snapshot(5);
    let first_frame = navigation::telemetry::wire::cellular_frame(&first).unwrap();
    let mut stream = ShortWrites {
        bytes: Vec::new(),
        limit: 7,
        blocked_flushes: 1,
    };
    assert!(!reports.service(&mut stream, start, || first).unwrap());
    let mut now = start;
    let mut complete = false;
    for _ in 0..first_frame.bytes().len() + 2 {
        now += Duration::from_millis(1);
        complete = reports
            .service(&mut stream, now, || {
                panic!("elapsed intervals must not replace an in-flight snapshot")
            })
            .unwrap();
        if complete {
            break;
        }
    }
    assert!(complete, "the bounded short-write stream did not complete");
    assert_eq!(stream.blocked_flushes, 0);
    assert_eq!(stream.bytes, first_frame.bytes());

    stream.limit = usize::MAX;
    let second = snapshot(50);
    let second_frame = navigation::telemetry::wire::cellular_frame(&second).unwrap();
    assert!(reports.service(&mut stream, now, || second).unwrap());
    assert_eq!(
        &stream.bytes[..first_frame.bytes().len()],
        first_frame.bytes()
    );
    assert_eq!(
        &stream.bytes[first_frame.bytes().len()..],
        second_frame.bytes()
    );
    assert!(!reports
        .service(&mut stream, now, || panic!("no duplicate report is due"))
        .unwrap());
}

#[test]
fn syslog_admission_preserves_summary_priority_and_immutable_partial_bytes() {
    let start = Instant::now();
    let mut reports = Reports::new(Duration::from_secs(1), start).unwrap();
    assert!(!reports
        .offer_frame(start, || json_log_frame(0, |_| panic!(
            "a due summary has priority"
        )))
        .unwrap());
    let mut summary = Vec::new();
    assert!(reports
        .service(&mut summary, start, || snapshot(1))
        .unwrap());
    assert!(reports
        .offer_frame(start, || json_log_frame(7, |bytes| {
            bytes[..4].copy_from_slice(&[0, 255, 10, 195]);
            Ok(4)
        }))
        .unwrap());
    assert!(!reports
        .offer_frame(start, || json_log_frame(8, |_| panic!(
            "a pending chunk owns the only slot"
        )))
        .unwrap());
    let mut peer = ShortWrites {
        bytes: Vec::new(),
        limit: 3,
        blocked_flushes: 1,
    };
    // Even when a summary becomes due, finish the same small diagnostic frame.
    let due = start + Duration::from_secs(1);
    let mut complete = false;
    for _ in 0..100 {
        complete = reports
            .service(&mut peer, due, || panic!("pending bytes are immutable"))
            .unwrap();
        if complete {
            break;
        }
    }
    assert!(complete);
    assert_eq!(
        peer.bytes,
        b"{\"v\":1,\"kind\":\"syslog\",\"seq\":7,\"lost\":null,\"hex\":\"00ff0ac3\"}\n"
    );
    assert!(!reports
        .offer_frame(due, || json_log_frame(8, |_| panic!(
            "summary must run next"
        )))
        .unwrap());
    let mut next = Vec::new();
    assert!(reports.service(&mut next, due, || snapshot(2)).unwrap());
    assert_eq!(
        next,
        navigation::telemetry::wire::cellular_frame(&snapshot(2))
            .unwrap()
            .bytes()
    );
}

#[test]
fn syslog_timeout_and_stream_replacement_never_replay_an_old_suffix() {
    let start = Instant::now();
    let mut reports = Reports::new(Duration::from_secs(60), start).unwrap();
    reports
        .service(&mut Vec::new(), start, || snapshot(1))
        .unwrap();
    assert!(reports
        .offer_frame(start, || json_log_frame(1, |bytes| {
            bytes[0] = 0xff;
            Ok(1)
        }))
        .unwrap());
    let mut peer = ShortWrites {
        bytes: Vec::new(),
        limit: 3,
        blocked_flushes: 0,
    };
    assert!(!reports
        .service(&mut peer, start, || panic!("no summary due"))
        .unwrap());
    assert_eq!(peer.bytes, b"{\"v");
    assert_eq!(
        reports
            .service(&mut peer, start + Duration::from_secs(3), || panic!(
                "no summary due"
            ))
            .unwrap_err()
            .kind(),
        io::ErrorKind::TimedOut
    );
    reports.reset_stream();
    let mut replacement = Vec::new();
    assert!(!reports
        .service(&mut replacement, start + Duration::from_secs(3), || panic!(
            "cadence retained"
        ))
        .unwrap());
    assert!(replacement.is_empty());
    assert!(reports
        .offer_frame(start + Duration::from_secs(3), || {
            json_log_frame(2, |bytes| {
                bytes[0] = b'z';
                Ok(1)
            })
        })
        .unwrap());
    assert!(reports
        .service(&mut replacement, start + Duration::from_secs(3), || panic!(
            "no summary due"
        ))
        .unwrap());
    assert_eq!(
        replacement,
        b"{\"v\":1,\"kind\":\"syslog\",\"seq\":2,\"lost\":null,\"hex\":\"7a\"}\n"
    );
}

#[test]
fn binary_log_uses_the_existing_slot_and_preserves_partial_frame() {
    use navigation::telemetry::wire::Frame;
    let start = Instant::now();
    let mut reports = Reports::new(Duration::from_secs(1), start).unwrap();
    let offer = |sequence, read: fn(&mut [u8]) -> io::Result<usize>| {
        logging::wire::protobuf_frame(sequence, read).map(|frame| frame.map(Frame::Binary))
    };
    assert!(!reports
        .offer_frame(start, || offer(0, |_| panic!("summary due")))
        .unwrap());
    reports
        .service(&mut Vec::new(), start, || snapshot(1))
        .unwrap();
    assert!(reports
        .offer_frame(start, || offer(7, |out| {
            out[..4].copy_from_slice(&[0, 255, 10, 195]);
            Ok(4)
        }))
        .unwrap());
    assert!(!reports
        .offer_frame(start, || offer(8, |_| panic!("frame already retained")))
        .unwrap());
    let mut peer = ShortWrites {
        bytes: Vec::new(),
        limit: 3,
        blocked_flushes: 1,
    };
    let due = start + Duration::from_secs(1);
    for _ in 0..10 {
        if reports
            .service(&mut peer, due, || {
                panic!("binary frame must finish before summary")
            })
            .unwrap()
        {
            break;
        }
    }
    assert_eq!(peer.bytes, [0xa8, 1, 8, 0, 8, 7, 18, 4, 0, 255, 10, 195]);
    assert!(!reports
        .offer_frame(due, || offer(8, |_| panic!("summary due")))
        .unwrap());
    let mut next = Vec::new();
    assert!(reports.service(&mut next, due, || snapshot(2)).unwrap());
    assert_eq!(
        next,
        navigation::telemetry::wire::cellular_frame(&snapshot(2))
            .unwrap()
            .bytes()
    );
}
