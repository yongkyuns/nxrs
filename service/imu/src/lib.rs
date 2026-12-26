//! Reusable IMU processing, latest measurements and acquisition ownership.
#![forbid(unsafe_code)]
use imu::{Device, DeviceError, Event, ImuSample, Session};
use messaging::{
    DeliveryResult, Rejected,
    control::{self, Control},
    reading::{self, Reading, Received, SourceState},
};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default)]
pub struct ImuProcessor {
    accel_bias: [f32; 3],
    gyro_bias: [f32; 3],
}
impl ImuProcessor {
    pub fn with_bias(accel_bias: [f32; 3], gyro_bias: [f32; 3]) -> Self {
        Self {
            accel_bias,
            gyro_bias,
        }
    }
    pub fn process(&mut self, mut sample: ImuSample) -> ImuSample {
        for index in 0..3 {
            sample.accel_mps2[index] -= self.accel_bias[index];
            sample.gyro_rps[index] -= self.gyro_bias[index];
        }
        sample
    }
}

pub struct Publisher<const READERS: usize>(reading::Publisher<ImuSample, READERS>);
pub struct Reader {
    samples: reading::Reader<ImuSample>,
    fresh_for: Duration,
}
impl<const READERS: usize> Publisher<READERS> {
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
    pub fn state(&self) -> SourceState {
        self.0.state()
    }
}
impl Reader {
    pub fn reading(&mut self, now: Instant) -> Reading<ImuSample> {
        self.samples.read(now, self.fresh_for)
    }
}
pub fn publication<const READERS: usize>(
    fresh_for: Duration,
) -> (Publisher<READERS>, [Reader; READERS]) {
    let (publisher, readers) = reading::publication(SourceState::default());
    (
        Publisher(publisher),
        readers.map(|samples| Reader { samples, fresh_for }),
    )
}

#[derive(Default)]
pub struct ImuService {
    processor: Option<ImuProcessor>,
    config: Option<imu::Config>,
}
pub struct ImuHandle {
    session: Option<Box<dyn Session + Send>>,
    fault: Option<SourceState>,
}
impl ImuService {
    pub fn new() -> Self {
        #[cfg(feature = "probe")]
        log::info!(target: "imu-service", "configured IMU service");
        Self::default()
    }
    pub fn with_processor(mut self, processor: ImuProcessor) -> Self {
        self.processor = Some(processor);
        self
    }
    /// Request operation requirements instead of the selected device's defaults.
    pub fn with_config(mut self, config: imu::Config) -> Self {
        self.config = Some(config);
        self
    }
    /// Direct ordered delivery on the HAL acquisition task. The consumer owns
    /// its admission policy, and the HAL retains any terminal result.
    pub fn start_on(
        self,
        device: &'static impl Device,
        sink: impl FnMut(Received<Event>) -> DeliveryResult<Event> + Send + 'static,
    ) -> Result<ImuHandle, DeviceError> {
        self.open(device, None, false, sink)
    }
    /// Optional pause/status control of the same direct acquisition. No second
    /// worker or message inbox is created. The control owner receives a retained
    /// completion from its existing wait point.
    pub fn start_controlled_on(
        self,
        device: &'static impl Device,
        mut sink: impl FnMut(Event) -> DeliveryResult<Event> + Send + 'static,
        wake: impl FnMut() + Send + 'static,
    ) -> Result<(ImuHandle, Control), DeviceError> {
        let (mut gate, control) = control::stream(wake);
        let handle = self.start_on(device, move |event| match event.value {
            Event::Sample(_) => gate.deliver(event.value, &mut sink),
            _ => sink(event.value),
        })?;
        Ok((handle, control))
    }
    /// Publish complete latest values before calling an independent ordered sink.
    pub fn start_published_on<const READERS: usize>(
        self,
        device: &'static impl Device,
        mut publisher: Publisher<READERS>,
        mut sink: impl FnMut(Received<Event>) -> DeliveryResult<Event> + Send + 'static,
    ) -> Result<ImuHandle, DeviceError> {
        let fault = publisher.state();
        self.open(device, Some(fault), false, move |event| {
            publisher.record(event);
            sink(event)
        })
    }
    /// Publish motion as usual and retain temperature events in the ordered sink.
    pub fn start_with_temperature_on<const READERS: usize>(
        self,
        device: &'static impl Device,
        mut publisher: Publisher<READERS>,
        mut sink: impl FnMut(Received<Event>) -> DeliveryResult<Event> + Send + 'static,
    ) -> Result<ImuHandle, DeviceError> {
        let fault = publisher.state();
        self.open(device, Some(fault), true, move |event| {
            publisher.record(event);
            sink(event)
        })
    }
    fn open(
        mut self,
        device: &'static impl Device,
        fault: Option<SourceState>,
        recording: bool,
        mut sink: impl FnMut(Received<Event>) -> DeliveryResult<Event> + Send + 'static,
    ) -> Result<ImuHandle, DeviceError> {
        let config = self.config.map_or_else(|| device.default_config(), Ok);
        let callback = move |mut event| {
            let original = event;
            if let (Some(processor), Event::Sample(sample)) = (&mut self.processor, &mut event) {
                *sample = processor.process(*sample);
            }
            sink(Received {
                value: event,
                at: Instant::now(),
            })
            .map_err(|error| Rejected {
                value: original,
                error: error.error,
            })
        };
        let result = config.and_then(|config| {
            if recording {
                device
                    .open_with_temperature(config, callback)
                    .map(|(session, _)| Box::new(session) as Box<dyn Session + Send>)
            } else {
                device
                    .open(config, callback)
                    .map(|(session, _)| Box::new(session) as Box<dyn Session + Send>)
            }
        });
        match result {
            Ok(session) => Ok(ImuHandle {
                session: Some(session),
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
}
impl ImuHandle {
    pub fn dropped(&self) -> u32 {
        self.session.as_ref().map_or(0, |session| session.dropped())
    }
    pub fn request_stop(&mut self) -> Result<(), DeviceError> {
        self.session
            .as_mut()
            .map_or(Ok(()), |session| session.request_stop())
    }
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
    pub fn stop(&mut self) -> Result<(), DeviceError> {
        let requested = self.request_stop();
        requested.and(self.join())
    }
    pub fn is_quiescent(&self) -> bool {
        self.session.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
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
        let mut handle = ImuHandle {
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
        let mut handle = ImuHandle {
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
