//! Product diagnostics use the selected system log and the existing link owner.
use logging::system_log as syslog;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

const DRAIN_INTERVAL: Duration = Duration::from_millis(100);
// Flat NuttX builtins share the logger across successive task invocations.
// The native callback owns no task descriptor, so our successful installation
// remains usable after the tracker exits. Admit one installer without making
// overlapping invocations wait in the logging facade's initialization loop.
const INSTALLING: u8 = 1;
const NATIVE_INSTALLED: u8 = 2;
static LOGGER_STATE: AtomicU8 = AtomicU8::new(0);

pub(super) fn install() -> io::Result<()> {
    if let Err(state) =
        LOGGER_STATE.compare_exchange(0, INSTALLING, Ordering::AcqRel, Ordering::Acquire)
    {
        return if state == NATIVE_INSTALLED {
            Ok(())
        } else {
            Err(io::ErrorKind::WouldBlock.into())
        };
    }
    let result = match syslog::sink() {
        Ok(sink) => {
            // A selected firmware sink must actually own the logger. Refuse
            // an existing backend instead of silently retaining another route.
            if logging::install(log::LevelFilter::Info, move |_, line| {
                let _ = sink.write(line.as_bytes());
            })
            .is_err()
            {
                let _ = sink.write(b"syslog: tracker logger already installed\n");
                Err(io::ErrorKind::AlreadyExists.into())
            } else {
                LOGGER_STATE.store(NATIVE_INSTALLED, Ordering::Release);
                return Ok(());
            }
        }
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            let _ = logging::install(log::LevelFilter::Info, |_, line| {
                let _ = io::stderr().lock().write_all(line.as_bytes());
            });
            Ok(())
        }
        Err(error) => Err(error),
    };
    LOGGER_STATE.store(0, Ordering::Release);
    result
}

/// One native reader and a rate allowance, moved with the telemetry endpoints.
/// No payload is retained here: an admitted chunk enters the destination's
/// existing frame slot. Sequence counts accepted chunks, not native records.
pub(super) struct Logs<R = syslog::Reader> {
    source: Option<R>,
    next: Instant,
    sequence: u64,
}

impl Logs {
    pub(super) fn open() -> io::Result<Self> {
        let source = match syslog::open() {
            Ok(reader) => Some(reader),
            Err(error) if error.kind() == io::ErrorKind::Unsupported => None,
            Err(error) => return Err(error),
        };
        Ok(Self::new(source, Instant::now()))
    }
}

impl<R: Read> Logs<R> {
    fn new(source: Option<R>, now: Instant) -> Self {
        Self {
            source,
            next: now,
            sequence: 0,
        }
    }

    pub(super) fn next_attempt(&self) -> Option<Instant> {
        self.source.as_ref().map(|_| self.next)
    }

    /// At most one admission attempt per 100 ms, including an empty or busy
    /// destination. The caller chooses one ready transport; its closure reads
    /// only after admission. No catch-up burst follows inactivity.
    pub(super) fn service(
        &mut self,
        offer: impl FnOnce(Instant, u64, &mut R) -> io::Result<bool>,
    ) -> io::Result<()> {
        self.service_with_clock(Instant::now, offer)
    }

    fn service_with_clock(
        &mut self,
        mut clock: impl FnMut() -> Instant,
        offer: impl FnOnce(Instant, u64, &mut R) -> io::Result<bool>,
    ) -> io::Result<()> {
        let now = clock();
        let Some(source) = self.source.as_mut().filter(|_| now >= self.next) else {
            return Ok(());
        };
        let result = offer(now, self.sequence, source);
        // Start the next allowance after this attempt finishes. Preemption or
        // work earlier in the owner turn cannot accumulate back-to-back reads.
        self.next = clock() + DRAIN_INTERVAL;
        if result? {
            self.sequence = self.sequence.wrapping_add(1);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admission_empty_and_backpressure_share_the_same_allowance() {
        let now = Instant::now();
        let mut logs = Logs::new(Some(&b"native bytes"[..]), now);
        let mut calls = 0;
        let mut offer = |_, sequence, source: &mut &[u8]| {
            calls += 1;
            assert_eq!(sequence, 0);
            if calls == 1 {
                return Ok(false); // Busy transport must not consume bytes.
            }
            let mut bytes = [0; 12];
            assert_eq!(source.read(&mut bytes)?, 12);
            assert_eq!(&bytes, b"native bytes");
            Ok(true)
        };
        logs.service_with_clock(|| now, &mut offer).unwrap();
        logs.service_with_clock(
            || now + DRAIN_INTERVAL - Duration::from_nanos(1),
            &mut offer,
        )
        .unwrap();
        logs.service_with_clock(|| now + DRAIN_INTERVAL, &mut offer)
            .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(logs.sequence, 1);

        // A long offline period earns one attempt, never accumulated credits.
        let later = now + Duration::from_secs(60);
        logs.service_with_clock(
            || later,
            |_, sequence, _| {
                assert_eq!(sequence, 1);
                Ok(false)
            },
        )
        .unwrap();
        logs.service_with_clock(
            || later,
            |_, _, _| panic!("must wait for the next allowance"),
        )
        .unwrap();
        logs.service_with_clock(
            || later + DRAIN_INTERVAL,
            |_, sequence, _| {
                assert_eq!(sequence, 1);
                Ok(true)
            },
        )
        .unwrap();
        assert_eq!(logs.sequence, 2);
    }

    #[test]
    fn unbound_source_does_no_work_and_source_error_keeps_its_cause() {
        let now = Instant::now();
        Logs::<&[u8]>::new(None, now)
            .service_with_clock(|| now, |_, _, _| panic!("unbound reader"))
            .unwrap();
        let mut logs = Logs::new(Some(&b""[..]), now);
        let error = logs
            .service_with_clock(|| now, |_, _, _| Err(io::Error::from_raw_os_error(5)))
            .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(5));
        assert_eq!(logs.sequence, 0);
    }

    #[test]
    fn a_preempted_attempt_cannot_spend_the_next_allowance() {
        let start = Instant::now();
        let finish = start + Duration::from_millis(250);
        let mut logs = Logs::new(Some(&b""[..]), start);
        let mut clock = [start, finish].into_iter();
        logs.service_with_clock(
            || clock.next().unwrap(),
            |now, _, _| {
                assert_eq!(now, start);
                Ok(true)
            },
        )
        .unwrap();
        logs.service_with_clock(|| finish, |_, _, _| panic!("preemption is not credit"))
            .unwrap();
        logs.service_with_clock(
            || finish + DRAIN_INTERVAL,
            |now, sequence, _| {
                assert_eq!(now, finish + DRAIN_INTERVAL);
                assert_eq!(sequence, 1);
                Ok(true)
            },
        )
        .unwrap();
    }
}
