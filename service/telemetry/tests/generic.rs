use std::io::{self, Write};
use std::time::{Duration, Instant};
use telemetry::collector::{Report, Reports};

struct Temperature(i16);

impl Report for Temperature {
    type Frame = [u8; 2];

    fn encode(&self) -> io::Result<Self::Frame> {
        Ok(self.0.to_le_bytes())
    }
}

#[derive(Default)]
struct Stream {
    bytes: Vec<u8>,
}

impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes.push(bytes[0]);
        Ok(1)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn unrelated_capability_can_publish_bounded_reports_and_ancillary_frames() {
    let now = Instant::now();
    let interval = Duration::from_secs(1);
    let mut reports = Reports::<Temperature>::new(interval, now).unwrap();
    let mut stream = Stream::default();
    assert!(!reports.offer_frame(now, || panic!("report due")).unwrap());
    assert!(!reports
        .service(&mut stream, now, || Temperature(250))
        .unwrap());
    assert!(!reports
        .offer_frame(now, || panic!("partial report"))
        .unwrap());
    assert!(reports
        .service(&mut stream, now, || panic!("already sampled"))
        .unwrap());
    assert!(reports.offer_frame(now, || Ok(Some([0xab, 0xcd]))).unwrap());
    assert!(!reports
        .service(&mut stream, now, || panic!("report not due"))
        .unwrap());
    assert!(reports
        .service(&mut stream, now, || panic!("report not due"))
        .unwrap());
    assert_eq!(stream.bytes, [250, 0, 0xab, 0xcd]);
    assert_eq!(reports.next_report(), now + interval);
}
