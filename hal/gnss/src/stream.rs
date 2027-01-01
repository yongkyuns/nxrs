//! GNSS acquisition delivery, latest readings and joined shutdown.
#![forbid(unsafe_code)]
#![allow(
    clippy::result_large_err,
    reason = "Rejected GNSS events retain ownership without allocation."
)]
use crate::{Device, DeviceError, Event, GnssFix, SatelliteReport, Session};
use messaging::{
    control::{self, Control},
    reading::{self, Reading, Received, SourceState},
    DeliveryResult, Rejected,
};
use std::time::{Duration, Instant};

/// Bounded latest-fix publisher with a fixed number of readers.
pub struct Publisher<const READERS: usize> {
    fixes: reading::Publisher<GnssFix, READERS>,
    satellites: reading::Publisher<SatelliteReport, READERS>,
    no_fix: SourceState,
}
/// Independent latest-fix and satellite-report reader with freshness checks.
pub struct Reader {
    fixes: reading::Reader<GnssFix>,
    satellites: reading::Reader<SatelliteReport>,
    no_fix: SourceState,
    fresh_for: Duration,
}
impl<const READERS: usize> Publisher<READERS> {
    /// Update publication state from an incoming timestamped receiver event.
    pub fn record(&mut self, event: Received<Event>) -> bool {
        match event.value {
            Event::Fix(fix) => {
                self.fixes.publish(fix, event.at);
                self.no_fix.set_stale(false);
            }
            Event::NoFix => self.no_fix.set_stale(true),
            Event::Satellites(report) => self.satellites.publish(report, event.at),
            Event::Failed(_) => return self.fixes.fail(),
            Event::Time(_) | Event::InvalidFrame | Event::AidingReady => {}
        }
        false
    }
    /// Return retained fix source state, including acquisition failure.
    pub fn state(&self) -> SourceState {
        self.fixes.state()
    }
}
impl Reader {
    /// Read the current fix, applying freshness at the supplied monotonic time.
    pub fn reading(&mut self, now: Instant) -> Reading<GnssFix> {
        let no_fix_before = self.no_fix.stale();
        let value = self.fixes.read(now, self.fresh_for);
        let no_fix_after = self.no_fix.stale();
        if self.no_fix.failed() || matches!(value, Reading::Fault) {
            Reading::Fault
        } else if no_fix_before || no_fix_after {
            Reading::Stale
        } else {
            value
        }
    }
    /// Read the current satellite report with freshness checks.
    pub fn satellites(&mut self, now: Instant) -> Reading<SatelliteReport> {
        self.satellites.read_with(now, |report| {
            Duration::from_millis(2 * u64::from(report.interval_ms.max(3_000)))
        })
    }
}
/// Create a publisher and fixed reader set with the requested freshness interval.
pub fn publication<const READERS: usize>(
    fresh_for: Duration,
) -> (Publisher<READERS>, [Reader; READERS]) {
    let fault = SourceState::default();
    let no_fix = fault.clone();
    let (fixes, fixes_readers) = reading::publication(fault.clone());
    let (satellites, satellites_readers) = reading::publication(fault);
    let mut satellites_readers = satellites_readers.into_iter();
    let readers = fixes_readers.map(|fixes| Reader {
        fixes,
        satellites: satellites_readers.next().unwrap(),
        no_fix: no_fix.clone(),
        fresh_for,
    });
    (
        Publisher {
            fixes,
            satellites,
            no_fix,
        },
        readers,
    )
}

/// Owned receiver acquisition session and optional aiding client.
pub struct Handle {
    session: Option<Box<dyn Session + Send>>,
    fault: Option<SourceState>,
}
/// Start acquisition with an ordered sink that also receives callback receipt time.
pub fn start(
    device: &'static impl Device,
    sink: impl FnMut(Received<Event>) -> DeliveryResult<Event> + Send + 'static,
) -> Result<Handle, DeviceError> {
    open(device, None, sink)
}
/// Optional pause/status control of the same direct acquisition. No second
/// worker or message inbox is created. The control owner receives a retained
/// completion from its existing wait point.
pub fn start_controlled(
    device: &'static impl Device,
    mut sink: impl FnMut(Event) -> DeliveryResult<Event> + Send + 'static,
    wake: impl FnMut() + Send + 'static,
) -> Result<(Handle, Control), DeviceError> {
    let (mut gate, control) = control::stream(wake);
    let handle = start(device, move |event| match event.value {
        Event::Fix(_) => gate.deliver(event.value, &mut sink),
        Event::InvalidFrame => gate.rejected_frame(event.value),
        _ => sink(event.value),
    })?;
    Ok((handle, control))
}
/// Start acquisition with a bounded latest-value publisher and an ordered consumer.
pub fn start_published<const READERS: usize>(
    device: &'static impl Device,
    mut publisher: Publisher<READERS>,
    mut sink: impl FnMut(Received<Event>) -> DeliveryResult<Event> + Send + 'static,
) -> Result<Handle, DeviceError> {
    let fault = publisher.state();
    open(device, Some(fault), move |event| {
        publisher.record(event);
        sink(event)
    })
}
fn open(
    device: &'static impl Device,
    fault: Option<SourceState>,
    mut sink: impl FnMut(Received<Event>) -> DeliveryResult<Event> + Send + 'static,
) -> Result<Handle, DeviceError> {
    let result = device.open(move |event| {
        let original = event;
        sink(Received {
            value: event,
            at: Instant::now(),
        })
        .map_err(|error| Rejected {
            value: original,
            error: error.error,
        })
    });
    match result {
        Ok(session) => Ok(Handle {
            session: Some(Box::new(session)),
            fault,
        }),
        Err(error) => {
            if let Some(fault) = &fault {
                fault.fail();
            }
            Err(error)
        }
    }
}

impl Handle {
    /// Take the session's optional exclusive receiver aiding handle.
    pub fn take_aiding(&mut self) -> Option<crate::AidingHandle> {
        self.session.as_mut()?.aiding()
    }
    /// Return the number of events rejected due to a full destination.
    pub fn dropped(&self) -> u32 {
        self.session.as_ref().map_or(0, |session| session.dropped())
    }
    /// Request cancellation and wake the acquisition task.
    pub fn request_stop(&mut self) -> Result<(), DeviceError> {
        self.session
            .as_mut()
            .map_or(Ok(()), |session| session.request_stop())
    }
    /// Join the acquisition and retain its original failure; retry if retirement is incomplete.
    pub fn join(&mut self) -> Result<(), DeviceError> {
        let Some(session) = self.session.as_mut() else {
            return Ok(());
        };
        let result = session.join();
        if session.is_finished() {
            if result.is_err() {
                let _ = session.join();
                if let Some(fault) = &self.fault {
                    fault.fail();
                }
            }
            self.session = None;
        }
        result
    }
    /// Join a completed acquisition without waiting for an active worker to finish.
    pub fn reap(&mut self) -> Option<DeviceError> {
        if !self
            .session
            .as_ref()
            .is_some_and(|session| session.is_finished())
        {
            return None;
        }
        let error = self.join().err().unwrap_or(DeviceError::Io);
        if let Some(fault) = &self.fault {
            fault.fail();
        }
        Some(error)
    }
    /// Request cancellation and join the acquisition.
    pub fn stop(&mut self) -> Result<(), DeviceError> {
        let requested = self.request_stop();
        requested.and(self.join())
    }
    /// Whether the session's acquisition handle has been retired.
    pub fn is_quiescent(&self) -> bool {
        self.session.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Completed;
    impl Session for Completed {
        fn request_stop(&mut self) -> Result<(), DeviceError> {
            Ok(())
        }
        fn join(&mut self) -> Result<(), DeviceError> {
            Err(DeviceError::Io)
        }
        fn is_finished(&self) -> bool {
            true
        }
        fn dropped(&self) -> u32 {
            0
        }
    }

    #[test]
    fn explicit_join_retains_terminal_fault_for_readers() {
        let (publisher, [mut reader]) = publication::<1>(Duration::from_secs(1));
        let mut handle = Handle {
            session: Some(Box::new(Completed)),
            fault: Some(publisher.state()),
        };
        assert_eq!(handle.join(), Err(DeviceError::Io));
        assert!(handle.is_quiescent());
        let now = Instant::now();
        assert_eq!(reader.reading(now), Reading::Fault);
        assert_eq!(reader.satellites(now), Reading::Fault);
    }

    #[test]
    fn satellites_and_no_fix_have_independent_freshness_and_one_terminal_state() {
        let (mut publisher, [mut reader]) = publication::<1>(Duration::from_secs(1));
        let now = Instant::now();
        let report = SatelliteReport::new(4, 0, None, 10_000, 0, []);
        publisher.record(Received {
            value: Event::Satellites(report),
            at: now,
        });
        publisher.record(Received {
            value: Event::NoFix,
            at: now,
        });
        assert_eq!(reader.reading(now), Reading::Stale);
        assert_eq!(
            reader.satellites(now + Duration::from_secs(10)),
            Reading::Live(report)
        );
        assert_eq!(
            reader.satellites(now + Duration::from_secs(20)),
            Reading::Stale
        );
        assert!(publisher.record(Received {
            value: Event::Failed(DeviceError::Io),
            at: now
        }));
        assert!(!publisher.record(Received {
            value: Event::Failed(DeviceError::Io),
            at: now
        }));
        assert_eq!(reader.reading(now), Reading::Fault);
        assert_eq!(reader.satellites(now), Reading::Fault);
    }
}
