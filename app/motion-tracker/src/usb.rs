//! Bounded JSON publication on the display owner's existing wait point.

use std::io::{self, Write};
use std::time::{Duration, Instant};
use telemetry::{publication::Publisher, wire, Snapshot};
use text::Text;

const RETRY: Duration = Duration::from_millis(10);
const FRAME_TIMEOUT: Duration = Duration::from_secs(3);

pub(super) struct Reports {
    output: Box<dyn Write>,
    publisher: Publisher<Snapshot, Text<768>>,
    wake: Option<Instant>,
}

impl Reports {
    pub(super) fn open(allow_blocking: bool) -> io::Result<Self> {
        let output: Box<dyn Write> = match console::try_stdout() {
            Ok(output) => Box::new(output),
            // Preserve headless diagnostic output on the native mock profile.
            Err(error) if error.kind() == io::ErrorKind::Unsupported && allow_blocking => {
                Box::new(io::stdout())
            }
            Err(error) => return Err(error),
        };
        Ok(Self::new(output))
    }

    fn new(output: Box<dyn Write>) -> Self {
        Self {
            output,
            publisher: Publisher::default(),
            wake: None,
        }
    }

    pub(super) fn offer(&mut self, snapshot: Snapshot, now: Instant) {
        self.publisher.offer(snapshot);
        self.wake.get_or_insert(now);
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.wake
    }

    pub(super) fn service(&mut self, now: Instant) -> io::Result<()> {
        if !self.wake.is_some_and(|wake| now >= wake) {
            return Ok(());
        }
        self.publisher
            .enqueue(&mut self.output, now, now + FRAME_TIMEOUT, wire::frame)?;
        self.wake = (!self.publisher.is_idle()).then_some(now + RETRY);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    use telemetry::Reading;

    #[derive(Default)]
    struct Reader {
        received: Vec<u8>,
        capacity: usize,
    }

    struct Port(Rc<RefCell<Reader>>);

    impl Write for Port {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let mut reader = self.0.borrow_mut();
            let count = bytes.len().min(reader.capacity);
            if count == 0 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            reader.capacity -= count;
            reader.received.extend_from_slice(&bytes[..count]);
            Ok(count)
        }

        fn flush(&mut self) -> io::Result<()> {
            panic!("a synchronous flush can wait for the reader");
        }
    }

    fn snapshot() -> Snapshot {
        Snapshot {
            imu: [Reading::Waiting; 2],
            gnss: Reading::Waiting,
            clock: None,
        }
    }

    #[test]
    fn a_full_console_retains_the_partial_line_and_coalesces_new_samples() {
        let reader = Rc::new(RefCell::new(Reader::default()));
        let mut reports = Reports::new(Box::new(Port(reader.clone())));
        let now = Instant::now();
        let first = snapshot();
        let old = Snapshot {
            gnss: Reading::Stale,
            ..first
        };
        let latest = Snapshot {
            gnss: Reading::Fault,
            ..first
        };

        reader.borrow_mut().capacity = 4;
        reports.offer(first, now);
        reports.service(now).unwrap();
        assert_eq!(reader.borrow().received, b"{\"v\"");

        reports.offer(old, now);
        reports.offer(latest, now);
        reports.service(now + RETRY).unwrap();
        assert_eq!(reports.deadline(), Some(now + 2 * RETRY));

        reader.borrow_mut().capacity = 1024;
        reports.service(now + 2 * RETRY).unwrap();
        reports.service(now + 3 * RETRY).unwrap();
        let mut expected = wire::frame(&first).unwrap().bytes().to_vec();
        expected.extend_from_slice(wire::frame(&latest).unwrap().bytes());
        assert_eq!(reader.borrow().received, expected);
        assert!(reports.deadline().is_none());
    }

    #[test]
    fn a_stalled_console_expires_even_as_new_samples_arrive() {
        let reader = Rc::new(RefCell::new(Reader::default()));
        let mut reports = Reports::new(Box::new(Port(reader)));
        let now = Instant::now();

        reports.offer(snapshot(), now);
        reports.service(now).unwrap();
        let expiration = now + FRAME_TIMEOUT;
        reports.offer(snapshot(), expiration);
        assert_eq!(
            reports.service(expiration).unwrap_err().kind(),
            io::ErrorKind::TimedOut,
        );
    }
}
