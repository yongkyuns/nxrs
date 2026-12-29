use super::*;

#[test]
fn pending_bytes_require_forward_acknowledgments() {
    let mut output = Output {
        queue: Queue::new(),
        offset: 0,
        next: 0,
        sent: 0,
        replay_at: None,
        progress_deadline: None,
        repair: None,
        probe: probe::Tx::new(),
    };
    let now = Instant::now();
    output.check_progress(now).unwrap();
    output.check_progress(now + PROGRESS_TIMEOUT).unwrap();

    // A controller unable to submit any bytes must also time out.
    output.queue.bytes.extend([0; 8]);
    output.check_progress(now).unwrap();
    assert_eq!(
        output
            .check_progress(now + PROGRESS_TIMEOUT)
            .unwrap_err()
            .kind(),
        io::ErrorKind::TimedOut
    );

    // A real ACK just before the deadline renews it. A duplicate or
    // backward ACK cannot extend it, even with more data queued.
    output.sent = 8;
    output.next = 8;
    let progress = now + PROGRESS_TIMEOUT - Duration::from_millis(1);
    output.acknowledge(4, progress).unwrap();
    output.check_progress(now + PROGRESS_TIMEOUT).unwrap();
    output
        .acknowledge(4, progress + Duration::from_secs(1))
        .unwrap();
    output
        .acknowledge(3, progress + Duration::from_secs(2))
        .unwrap();
    assert_eq!(
        output
            .check_progress(progress + PROGRESS_TIMEOUT)
            .unwrap_err()
            .kind(),
        io::ErrorKind::TimedOut
    );
    output.acknowledge(8, progress + PROGRESS_TIMEOUT).unwrap();
    output
        .check_progress(progress + PROGRESS_TIMEOUT * 2)
        .unwrap();
    assert!(output.progress_deadline.is_none());
}
