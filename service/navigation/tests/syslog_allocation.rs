//! Isolated Rust-allocation witness for the production diagnostic codec and
//! publication path. Native RAMLOG, TLS/native allocation and timing are outside
//! this host witness. First use is measured before any diagnostic warm-up.
#![forbid(unsafe_code)]

use navigation::telemetry::{collector::Reports, Reading, Snapshot};
use nxrs_allocation_probe::{begin_measurement, Tracking};
use std::alloc::System;
use std::io::{self, Write};
use std::time::{Duration, Instant};

#[global_allocator]
static ALLOCATOR: Tracking<System> = Tracking::new(System);

struct Peer {
    bytes: [u8; navigation::telemetry::wire::CELLULAR_FRAME_BYTES],
    len: usize,
    limit: usize,
    blocked: bool,
}

impl Peer {
    fn new(limit: usize) -> Self {
        Self {
            bytes: [0; navigation::telemetry::wire::CELLULAR_FRAME_BYTES],
            len: 0,
            limit,
            blocked: false,
        }
    }
}

impl Write for Peer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.blocked {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let count = bytes.len().min(self.limit);
        self.bytes[self.len..self.len + count].copy_from_slice(&bytes[..count]);
        self.len += count;
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn log_frame(
    encoding: logging::wire::Encoding,
    sequence: u64,
    read: impl FnOnce(&mut [u8]) -> std::io::Result<usize>,
) -> std::io::Result<Option<navigation::telemetry::wire::Frame<288>>> {
    use logging::wire::{protobuf_frame, syslog_frame, Encoding};
    use navigation::telemetry::wire::Frame;
    match encoding {
        Encoding::Json => syslog_frame(sequence, read).map(|frame| frame.map(Frame::Text)),
        Encoding::Protobuf => protobuf_frame(sequence, read).map(|frame| frame.map(Frame::Binary)),
    }
}

fn sample() -> Snapshot {
    Snapshot {
        imu: [Reading::Waiting; 2],
        gnss: Reading::Waiting,
        clock: None,
    }
}

fn path(encoding: logging::wire::Encoding) {
    let now = Instant::now();
    let mut reports = Reports::new(Duration::from_secs(60), now).unwrap();
    assert!(!reports
        .offer_frame(now, || log_frame(encoding, 0, |_| panic!(
            "due summary has priority"
        )))
        .unwrap());
    reports.service(&mut Peer::new(288), now, sample).unwrap();
    assert!(reports
        .offer_frame(now, || log_frame(encoding, u64::MAX, |bytes| {
            bytes.fill(0xff);
            Ok(bytes.len())
        }))
        .unwrap());
    assert!(!reports
        .offer_frame(now, || log_frame(encoding, 1, |_| panic!(
            "only one retained frame"
        )))
        .unwrap());
    let mut peer = Peer::new(7);
    assert!(!reports
        .service(&mut peer, now, || panic!("no summary due"))
        .unwrap());
    peer.blocked = true;
    assert!(!reports
        .service(&mut peer, now, || panic!("no summary due"))
        .unwrap());
    peer.blocked = false;
    while reports.in_flight() {
        reports
            .service(&mut peer, now, || panic!("no summary due"))
            .unwrap();
    }
    match encoding {
        logging::wire::Encoding::Json => {
            assert!(peer.bytes[..peer.len].starts_with(
                b"{\"v\":1,\"kind\":\"syslog\",\"seq\":18446744073709551615,\"lost\":null,\"hex\":\""
            ));
            assert!(peer.bytes[..peer.len].ends_with(b"\"}\n"));
        }
        logging::wire::Encoding::Protobuf => {
            assert_eq!(peer.len, 113);
            assert_eq!(&peer.bytes[..4], &[0xa8, 1, 109, 0]);
            assert_eq!(&peer.bytes[17..peer.len], &[0xff; 96]);
        }
    }

    assert!(!reports
        .offer_frame(now, || log_frame(encoding, 1, |_| Ok(0)))
        .unwrap());
    for kind in [io::ErrorKind::WouldBlock, io::ErrorKind::Interrupted] {
        assert!(!reports
            .offer_frame(now, || log_frame(encoding, 1, |_| Err(kind.into())))
            .unwrap());
    }
    assert_eq!(
        reports
            .offer_frame(now, || log_frame(encoding, 1, |_| Err(
                io::Error::from_raw_os_error(5)
            )))
            .unwrap_err()
            .raw_os_error(),
        Some(5)
    );
    assert!(reports
        .offer_frame(now, || log_frame(encoding, 1, |bytes| {
            bytes[0] = b'a';
            Ok(1)
        }))
        .unwrap());
    assert_eq!(
        reports
            .service(&mut Peer::new(1), now + Duration::from_secs(3), sample)
            .unwrap_err()
            .kind(),
        io::ErrorKind::TimedOut
    );
    reports.reset_stream();
    assert!(!reports.in_flight());
}

fn main() {
    begin_measurement();
    use logging::wire::Encoding;
    for (encoding, case) in [
        (Encoding::Json, "syslog-chunk"),
        (Encoding::Protobuf, "syslog-protobuf"),
    ] {
        for phase in ["first", "repeated"] {
            let before = ALLOCATOR.snapshot();
            path(encoding);
            let after = ALLOCATOR.snapshot();
            after.no_allocator_calls_since(before).unwrap();
            after.report(before, "telemetry", case, phase);
        }
    }
    let before = ALLOCATOR.snapshot();
    let owned = std::hint::black_box(String::from("allocated diagnostic control"));
    let after = ALLOCATOR.snapshot();
    assert!(after.alloc > before.alloc);
    assert!(after.no_allocator_calls_since(before).is_err());
    after.report(before, "telemetry", "syslog-allocating-control", "control");
    drop(owned);
}
