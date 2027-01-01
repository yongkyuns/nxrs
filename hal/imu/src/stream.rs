//! IMU acquisition delivery, latest readings and joined shutdown.
#![forbid(unsafe_code)]
use crate::{Config, Device, DeviceError, Event, ImuSample, Session};
use messaging::{
    control::{self, Control},
    reading::{self, Reading, Received, SourceState},
    DeliveryResult, Rejected,
};
use std::time::{Duration, Instant};

/// Bounded latest-motion publisher with a fixed number of readers.
pub struct Publisher<const READERS: usize>(reading::Publisher<ImuSample, READERS>);
/// Independent reader of the published latest motion observation.
pub struct Reader {
    samples: reading::Reader<ImuSample>,
    fresh_for: Duration,
}
impl<const READERS: usize> Publisher<READERS> {
    /// Update freshness and source state from a timestamped acquisition event.
    pub fn record(&mut self, event: Received<Event>) -> bool {
        match event.value {
            Event::Sample(sample) => {
                self.0.publish(sample, event.at);
                false
            }
            Event::Failed(_) => self.0.fail(),
            Event::Temperature(_) => false,
        }
    }
    /// Return retained source state, including terminal failure.
    pub fn state(&self) -> SourceState {
        self.0.state()
    }
}
impl Reader {
    /// Read the latest motion observation with freshness checks.
    pub fn reading(&mut self, now: Instant) -> Reading<ImuSample> {
        self.samples.read(now, self.fresh_for)
    }
}
/// Create a publisher and fixed reader set using the supplied freshness interval.
pub fn publication<const READERS: usize>(
    fresh_for: Duration,
) -> (Publisher<READERS>, [Reader; READERS]) {
    let (publisher, readers) = reading::publication(SourceState::default());
    (
        Publisher(publisher),
        readers.map(|samples| Reader { samples, fresh_for }),
    )
}

/// Owned motion acquisition handle retained until joined or reaped.
pub struct Handle {
    session: Option<Box<dyn Session + Send>>,
    fault: Option<SourceState>,
}
/// Start acquisition with an ordered sink that also receives callback receipt time.
pub fn start(
    device: &'static impl Device,
    sink: impl FnMut(Received<Event>) -> DeliveryResult<Event> + Send + 'static,
) -> Result<Handle, DeviceError> {
    open(device, None, false, None, sink)
}
/// Start ordered acquisition with explicit sampling and delivery requirements.
pub fn start_with_config(
    device: &'static impl Device,
    config: Config,
    sink: impl FnMut(Received<Event>) -> DeliveryResult<Event> + Send + 'static,
) -> Result<Handle, DeviceError> {
    open(device, None, false, Some(config), sink)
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
        Event::Sample(_) => gate.deliver(event.value, &mut sink),
        _ => sink(event.value),
    })?;
    Ok((handle, control))
}
/// Publish complete latest values before calling an independent ordered sink.
pub fn start_published<const READERS: usize>(
    device: &'static impl Device,
    mut publisher: Publisher<READERS>,
    mut sink: impl FnMut(Received<Event>) -> DeliveryResult<Event> + Send + 'static,
) -> Result<Handle, DeviceError> {
    let fault = publisher.state();
    open(device, Some(fault), false, None, move |event| {
        publisher.record(event);
        sink(event)
    })
}
/// Publish motion and deliver temperature events through the same ordered sink.
pub fn start_with_temperature<const READERS: usize>(
    device: &'static impl Device,
    mut publisher: Publisher<READERS>,
    mut sink: impl FnMut(Received<Event>) -> DeliveryResult<Event> + Send + 'static,
) -> Result<Handle, DeviceError> {
    let fault = publisher.state();
    open(device, Some(fault), true, None, move |event| {
        publisher.record(event);
        sink(event)
    })
}
fn open(
    device: &'static impl Device,
    fault: Option<SourceState>,
    recording: bool,
    config: Option<Config>,
    mut sink: impl FnMut(Received<Event>) -> DeliveryResult<Event> + Send + 'static,
) -> Result<Handle, DeviceError> {
    let callback = move |event| {
        let original = event;
        sink(Received {
            value: event,
            at: Instant::now(),
        })
        .map_err(|error| Rejected {
            value: original,
            error: error.error,
        })
    };
    let result = if recording {
        device
            .default_config()
            .and_then(|config| device.open_with_temperature(config, callback))
            .map(|(session, _)| Box::new(session) as Box<dyn Session + Send>)
    } else if let Some(config) = config {
        device
            .open(config, callback)
            .map(|(session, _)| Box::new(session) as Box<dyn Session + Send>)
    } else {
        device
            .open_default(callback)
            .map(|session| Box::new(session) as Box<dyn Session + Send>)
    };
    match result {
        Ok(session) => {
            #[cfg(feature = "probe")]
            log::info!(target: "imu", "acquisition started");
            Ok(Handle {
                session: Some(session),
                fault,
            })
        }
        Err(error) => {
            if let Some(fault) = &fault {
                fault.fail();
            }
            Err(error)
        }
    }
}

impl Handle {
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
    /// Join a terminal acquisition, even if its fault notification was rejected.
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
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    };

    struct Completed(Arc<AtomicBool>, Arc<AtomicUsize>);
    impl Session for Completed {
        fn request_stop(&mut self) -> Result<(), DeviceError> {
            Err(DeviceError::Io)
        }
        fn join(&mut self) -> Result<(), DeviceError> {
            self.1.fetch_add(1, Ordering::Relaxed);
            Err(DeviceError::Io)
        }
        fn is_finished(&self) -> bool {
            self.0.load(Ordering::Relaxed)
        }
        fn dropped(&self) -> u32 {
            0
        }
    }
    #[test]
    fn terminal_result_faults_all_readers_and_incomplete_join_retains_owner() {
        let (mut publisher, [mut first, mut second]) = publication::<2>(Duration::from_secs(1));
        let fault = publisher.state();
        let now = Instant::now();
        let sample = ImuSample {
            sequence: 1,
            timestamp_us: 0,
            is_capture_time: false,
            sample_interval_us: 10_000,
            accel_mps2: [0.0; 3],
            gyro_rps: [0.0; 3],
        };
        publisher.record(Received {
            value: Event::Sample(sample),
            at: now,
        });
        drop(publisher);
        let finished = Arc::new(AtomicBool::new(false));
        let joins = Arc::new(AtomicUsize::new(0));
        let mut handle = Handle {
            session: Some(Box::new(Completed(finished.clone(), joins.clone()))),
            fault: Some(fault),
        };
        assert_eq!(handle.stop(), Err(DeviceError::Io));
        assert!(!handle.is_quiescent());
        assert_eq!(first.reading(now), Reading::Live(sample));
        finished.store(true, Ordering::Relaxed);
        assert_eq!(handle.reap(), Some(DeviceError::Io));
        assert_eq!(handle.reap(), None);
        assert!(handle.is_quiescent());
        assert_eq!(first.reading(now), Reading::Fault);
        assert_eq!(second.reading(now), Reading::Fault);
        assert_eq!(joins.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn explicit_join_retains_terminal_fault_for_readers() {
        let (publisher, [mut reader]) = publication::<1>(Duration::from_secs(1));
        let mut handle = Handle {
            session: Some(Box::new(Completed(
                Arc::new(AtomicBool::new(true)),
                Arc::new(AtomicUsize::new(0)),
            ))),
            fault: Some(publisher.state()),
        };
        assert_eq!(handle.join(), Err(DeviceError::Io));
        assert!(handle.is_quiescent());
        assert_eq!(reader.reading(Instant::now()), Reading::Fault);
    }
}
