//! The real compact producer is drained by one caller-owned collector stream.
#![cfg(feature = "logs")]

use logging::compact::{self, Batch};
use std::io::{self, Write};
use std::time::{Duration, Instant};
use telemetry::{collector::Reports, wire, Reading, Snapshot};

const FIRMWARE: [u8; 32] = [0xab; 32];
const INTERVAL: Duration = Duration::from_secs(10);

fn snapshot() -> Snapshot {
    Snapshot {
        imu: [Reading::Waiting, Reading::Fault],
        gnss: Reading::Waiting,
        clock: None,
    }
}

fn drain() -> Batch {
    let mut batch = Batch::new();
    assert!(compact::try_drain(&mut batch));
    batch
}

fn record(value: u32) -> Batch {
    logging::info!("collector fixture {}", value);
    let batch = drain();
    assert_eq!(batch.records(), 1);
    batch
}

struct Stream {
    bytes: Vec<u8>,
    limit: usize,
    write_error: Option<io::ErrorKind>,
    flush_error: Option<io::ErrorKind>,
    writes: usize,
    flushes: usize,
}

impl Default for Stream {
    fn default() -> Self {
        Self {
            bytes: Vec::new(),
            limit: usize::MAX,
            write_error: None,
            flush_error: None,
            writes: 0,
            flushes: 0,
        }
    }
}

impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.writes += 1;
        if let Some(error) = self.write_error {
            return Err(error.into());
        }
        let count = self.limit.min(bytes.len());
        self.bytes.extend_from_slice(&bytes[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flushes += 1;
        match self.flush_error {
            Some(error) => Err(error.into()),
            None => Ok(()),
        }
    }
}

fn no_snapshot() -> Snapshot {
    panic!("an in-flight frame or unused allowance must not sample")
}

fn no_batch() -> Option<Batch> {
    panic!("a summary or unused allowance must not drain logs")
}

fn start(now: Instant) -> (Reports, Stream) {
    start_with_interval(now, INTERVAL)
}

fn start_with_interval(now: Instant, interval: Duration) -> (Reports, Stream) {
    let mut reports = Reports::new(interval, now).unwrap();
    let mut stream = Stream::default();
    assert!(reports
        .service_with_logs(&mut stream, now, snapshot, FIRMWARE, no_batch)
        .unwrap());
    assert_eq!(
        stream.bytes,
        wire::cellular_frame(&snapshot()).unwrap().bytes()
    );
    (reports, stream)
}

fn partial_batch_preserves_order_and_due_summary_has_next_turn() {
    let now = Instant::now();
    let (mut reports, mut stream) = start_with_interval(now, Duration::from_secs(1));
    let summary = stream.bytes.clone();
    let batch = record(1);
    let expected =
        wire::logs::frame(&FIRMWARE, batch.dropped(), batch.lengths(), batch.bytes()).unwrap();
    stream.limit = 7;
    let first = now + Duration::from_millis(1);
    assert!(!reports
        .service_with_logs(&mut stream, first, no_snapshot, FIRMWARE, || Some(batch))
        .unwrap());
    assert!(reports.in_flight());

    // Make a summary due while the log frame still owns the stream, without
    // crossing its timeout. A short summary interval isolates this ordering.
    let due = now + Duration::from_secs(2);
    for _ in 0..expected.bytes().len() {
        let calls = (stream.writes, stream.flushes);
        let complete = reports
            .service_with_logs(&mut stream, due, no_snapshot, FIRMWARE, no_batch)
            .unwrap();
        assert!(stream.writes - calls.0 <= 1);
        assert!(stream.flushes - calls.1 <= 1);
        if complete {
            break;
        }
    }
    assert!(!reports.in_flight());
    assert_eq!(&stream.bytes[..summary.len()], summary);
    assert_eq!(&stream.bytes[summary.len()..], expected.bytes());

    stream.limit = usize::MAX;
    assert!(reports
        .service_with_logs(&mut stream, due, snapshot, FIRMWARE, no_batch)
        .unwrap());
    assert_eq!(
        &stream.bytes[summary.len() + expected.bytes().len()..],
        summary
    );
    let batch = record(2);
    assert!(reports
        .service_with_logs(&mut stream, due, no_snapshot, FIRMWARE, || Some(batch))
        .unwrap());
    let calls = (stream.writes, stream.flushes);
    assert!(!reports
        .service_with_logs(&mut stream, due, no_snapshot, FIRMWARE, no_batch)
        .unwrap());
    assert_eq!((stream.writes, stream.flushes), calls);
}

fn empty_and_busy_drains_spend_one_bounded_allowance() {
    for available in [false, true] {
        let now = Instant::now();
        let (mut reports, mut stream) = start(now);
        let before = (stream.writes, stream.flushes);
        let first = now + Duration::from_millis(1);
        assert!(!reports
            .service_with_logs(&mut stream, first, no_snapshot, FIRMWARE, || {
                available.then(drain)
            })
            .unwrap());
        assert!(!reports
            .service_with_logs(
                &mut stream,
                first + INTERVAL - Duration::from_millis(2),
                no_snapshot,
                FIRMWARE,
                no_batch,
            )
            .unwrap());
        assert_eq!((stream.writes, stream.flushes), before);
    }
}

fn failed_stream_discards_records_once_and_reports_loss_on_replacement() {
    let now = Instant::now();
    let (mut reports, _) = start(now);
    let mut broken = Stream {
        limit: 7,
        ..Stream::default()
    };
    let batch = record(3);
    let producer_drops = batch.dropped();
    assert!(!reports
        .service_with_logs(
            &mut broken,
            now + Duration::from_millis(1),
            no_snapshot,
            FIRMWARE,
            || Some(batch),
        )
        .unwrap());
    assert_eq!(broken.bytes.len(), 7);
    broken.write_error = Some(io::ErrorKind::ConnectionReset);
    assert_eq!(
        reports
            .service_with_logs(
                &mut broken,
                now + Duration::from_millis(2),
                no_snapshot,
                FIRMWARE,
                no_batch,
            )
            .unwrap_err()
            .kind(),
        io::ErrorKind::ConnectionReset,
    );
    reports.reset_stream();
    reports.reset_stream();
    assert_eq!(reports.discarded_logs(), 1);

    let mut replacement = Stream::default();
    assert!(!reports
        .service_with_logs(
            &mut replacement,
            now + Duration::from_secs(1),
            no_snapshot,
            FIRMWARE,
            no_batch,
        )
        .unwrap());
    assert!(replacement.bytes.is_empty());
    let due = now + INTERVAL + Duration::from_millis(1);
    assert!(reports
        .service_with_logs(&mut replacement, due, snapshot, FIRMWARE, no_batch)
        .unwrap());
    let summary_len = replacement.bytes.len();
    assert!(reports
        .service_with_logs(&mut replacement, due, no_snapshot, FIRMWARE, || Some(
            drain()
        ))
        .unwrap());
    let loss = wire::logs::frame(&FIRMWARE, producer_drops + 1, &[], &[]).unwrap();
    assert_eq!(&replacement.bytes[summary_len..], loss.bytes());
    reports.reset_stream();
    assert_eq!(reports.discarded_logs(), 1);

    let next = due + INTERVAL;
    assert!(reports
        .service_with_logs(&mut replacement, next, snapshot, FIRMWARE, no_batch)
        .unwrap());
    let calls = (replacement.writes, replacement.flushes);
    assert!(!reports
        .service_with_logs(&mut replacement, next, no_snapshot, FIRMWARE, || Some(
            drain()
        ))
        .unwrap());
    assert_eq!((replacement.writes, replacement.flushes), calls);
}

fn producer_loss_is_cumulative_and_empty_updates_are_not_repeated() {
    let before = drain().dropped();
    let oversize = [0xffu8; compact::MAX_RECORD_BYTES + 1];
    logging::info!("oversized collector fixture {}", oversize.as_slice());
    let batch = drain();
    assert_eq!(batch.records(), 0);
    assert_eq!(batch.dropped(), before + 1);
    let now = Instant::now();
    let (mut reports, mut stream) = start(now);
    let summary_len = stream.bytes.len();
    assert!(reports
        .service_with_logs(&mut stream, now, no_snapshot, FIRMWARE, || Some(batch))
        .unwrap());
    let expected = wire::logs::frame(&FIRMWARE, before + 1, &[], &[]).unwrap();
    assert_eq!(&stream.bytes[summary_len..], expected.bytes());
    assert_eq!(reports.discarded_logs(), 0);

    let next = now + INTERVAL;
    assert!(reports
        .service_with_logs(&mut stream, next, snapshot, FIRMWARE, no_batch)
        .unwrap());
    let calls = (stream.writes, stream.flushes);
    assert!(!reports
        .service_with_logs(&mut stream, next, no_snapshot, FIRMWARE, || Some(drain()))
        .unwrap());
    assert_eq!((stream.writes, stream.flushes), calls);
}

fn blocked_write_and_flush_expire_without_rewriting_or_interleaving() {
    for flush in [false, true] {
        let now = Instant::now();
        let (mut reports, _) = start(now);
        let mut blocked = Stream::default();
        if flush {
            blocked.flush_error = Some(io::ErrorKind::WouldBlock);
        } else {
            blocked.write_error = Some(io::ErrorKind::WouldBlock);
        }
        let batch = record(4);
        let expected =
            wire::logs::frame(&FIRMWARE, batch.dropped(), batch.lengths(), batch.bytes()).unwrap();
        let first = now + Duration::from_millis(1);
        assert!(!reports
            .service_with_logs(&mut blocked, first, no_snapshot, FIRMWARE, || Some(batch))
            .unwrap());
        assert!(reports.in_flight());
        assert_eq!(blocked.writes, 1);
        assert_eq!(blocked.flushes, usize::from(flush));
        if flush {
            assert_eq!(blocked.bytes, expected.bytes());
            blocked.flush_error = Some(io::ErrorKind::Interrupted);
        } else {
            assert!(blocked.bytes.is_empty());
            blocked.write_error = Some(io::ErrorKind::Interrupted);
        }
        assert!(!reports
            .service_with_logs(
                &mut blocked,
                first + Duration::from_secs(1),
                no_snapshot,
                FIRMWARE,
                no_batch,
            )
            .unwrap());
        assert_eq!(blocked.writes, if flush { 1 } else { 2 });
        let calls = (blocked.writes, blocked.flushes);
        assert_eq!(
            reports
                .service_with_logs(
                    &mut blocked,
                    first + Duration::from_secs(3),
                    no_snapshot,
                    FIRMWARE,
                    no_batch,
                )
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut,
        );
        assert_eq!((blocked.writes, blocked.flushes), calls);
        reports.reset_stream();
        assert_eq!(reports.discarded_logs(), 1);
    }

    let now = Instant::now();
    let (mut reports, _) = start(now);
    let mut zero = Stream {
        limit: 0,
        ..Stream::default()
    };
    let batch = record(5);
    assert_eq!(
        reports
            .service_with_logs(&mut zero, now, no_snapshot, FIRMWARE, || Some(batch))
            .unwrap_err()
            .kind(),
        io::ErrorKind::WriteZero,
    );
    assert_eq!(zero.flushes, 0);
    reports.reset_stream();
    assert_eq!(reports.discarded_logs(), 1);
}

fn successful_flush_retires_batch_without_counting_a_loss() {
    let now = Instant::now();
    let (mut reports, _) = start(now);
    let mut stream = Stream {
        flush_error: Some(io::ErrorKind::WouldBlock),
        ..Stream::default()
    };
    let batch = record(6);
    assert!(!reports
        .service_with_logs(&mut stream, now, no_snapshot, FIRMWARE, || Some(batch))
        .unwrap());
    let bytes = stream.bytes.clone();
    assert_eq!((stream.writes, stream.flushes), (1, 1));
    stream.flush_error = None;
    assert!(reports
        .service_with_logs(&mut stream, now, no_snapshot, FIRMWARE, no_batch)
        .unwrap());
    assert_eq!((stream.writes, stream.flushes), (1, 2));
    assert_eq!(stream.bytes, bytes);
    reports.reset_stream();
    assert_eq!(reports.discarded_logs(), 0);
}

#[test]
fn compact_collector_public_contract() {
    // The defmt producer is process-global. Keep all real-producer witnesses in
    // one test; pure wire validation is independent of that global logger.
    assert_eq!(drain().records(), 0);
    partial_batch_preserves_order_and_due_summary_has_next_turn();
    empty_and_busy_drains_spend_one_bounded_allowance();
    producer_loss_is_cumulative_and_empty_updates_are_not_repeated();
    failed_stream_discards_records_once_and_reports_loss_on_replacement();
    blocked_write_and_flush_expire_without_rewriting_or_interleaving();
    successful_flush_retires_batch_without_counting_a_loss();
}
