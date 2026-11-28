//! Own configured acquisition sessions and track normalized observations.
//! HALs acquire and deliver samples. The caller dispatches events and deadlines.

use messaging::{DeliveryResult, Sender};
use std::time::{Duration, Instant};

mod fixed;
pub use fixed::{fixed_readers, FixedReader, Publisher};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reading<T> {
    Waiting,
    Live(T),
    Stale,
    Fault,
}

#[derive(Clone, Copy)]
enum Latest<T> {
    Waiting,
    Sample { value: T, received: Instant },
    Stale,
    Fault,
}

#[derive(Clone, Copy)]
struct Source<T> {
    latest: Latest<T>,
    fresh_for: Duration,
}

impl<T: Copy> Source<T> {
    fn new(fresh_for: Duration) -> Self {
        Self {
            latest: Latest::Waiting,
            fresh_for,
        }
    }

    fn receive(&mut self, value: T, received: Instant) {
        if !matches!(self.latest, Latest::Fault) {
            self.latest = Latest::Sample { value, received };
        }
    }

    fn fail(&mut self) -> bool {
        let first = !matches!(self.latest, Latest::Fault);
        self.latest = Latest::Fault;
        first
    }

    fn stale(&mut self) {
        if !matches!(self.latest, Latest::Fault) {
            self.latest = Latest::Stale;
        }
    }

    fn reading(&self, now: Instant) -> Reading<T> {
        match self.latest {
            Latest::Waiting => Reading::Waiting,
            Latest::Sample { value, received }
                if now.saturating_duration_since(received) < self.fresh_for =>
            {
                Reading::Live(value)
            }
            Latest::Sample { .. } | Latest::Stale => Reading::Stale,
            Latest::Fault => Reading::Fault,
        }
    }
}

/// Observations for one acquisition lifetime. Faults remain visible for that
/// lifetime, even if a sample that was already queued arrives afterward.
pub struct Observations<const IMUS: usize> {
    imu: [Source<imu::ImuSample>; IMUS],
    gnss: Option<Source<gnss::GnssFix>>,
}

#[derive(Clone, Copy)]
pub struct Snapshot<const IMUS: usize> {
    pub imu: [Reading<imu::ImuSample>; IMUS],
    /// An unconfigured receiver has no reading. A configured receiver without a
    /// fix reports `Waiting`.
    pub gnss: Option<Reading<gnss::GnssFix>>,
}

impl<const IMUS: usize> Observations<IMUS> {
    pub fn new(imu_fresh_for: Duration, gnss_fresh_for: Option<Duration>) -> Self {
        Self {
            imu: [Source::new(imu_fresh_for); IMUS],
            gnss: gnss_fresh_for.map(Source::new),
        }
    }

    /// Record a sample for an IMU ordinal configured by the caller.
    ///
    /// # Panics
    ///
    /// Panics if `index` is outside the configured IMU array.
    pub fn imu_sample(&mut self, index: usize, sample: imu::ImuSample, received: Instant) {
        self.imu[index].receive(sample, received);
    }

    /// Return whether this is the first fault for the configured IMU ordinal.
    ///
    /// # Panics
    ///
    /// Panics if `index` is outside the configured IMU array.
    pub fn imu_failed(&mut self, index: usize) -> bool {
        self.imu[index].fail()
    }

    pub fn gnss_fix(&mut self, fix: gnss::GnssFix, received: Instant) {
        if let Some(source) = &mut self.gnss {
            source.receive(fix, received);
        }
    }

    /// Return whether the configured receiver has just entered the fault state.
    pub fn gnss_failed(&mut self) -> bool {
        self.gnss.as_mut().is_some_and(Source::fail)
    }

    pub fn snapshot(&self, now: Instant) -> Snapshot<IMUS> {
        Snapshot {
            imu: self.imu.each_ref().map(|source| source.reading(now)),
            gnss: self.gnss.as_ref().map(|source| source.reading(now)),
        }
    }

    fn observe(&mut self, observation: &Observation) -> Option<SensorFault> {
        let received = observation.received;
        match observation.input {
            Input::Imu(index, imu::Event::Sample(sample)) => {
                self.imu_sample(index, sample, received)
            }
            Input::Gnss(gnss::Event::Fix(fix)) => self.gnss_fix(fix, received),
            Input::Gnss(gnss::Event::NoFix) => {
                if let Some(source) = &mut self.gnss {
                    source.stale();
                }
            }
            Input::Gnss(
                gnss::Event::Satellites(_) | gnss::Event::InvalidFrame | gnss::Event::AidingReady,
            ) => {}
            Input::Imu(index, imu::Event::Failed(error)) => {
                return self
                    .imu_failed(index)
                    .then_some(SensorFault::Imu(index, error));
            }
            Input::Gnss(gnss::Event::Failed(error)) => {
                return self.gnss_failed().then_some(SensorFault::Gnss(error));
            }
        }
        None
    }
}

enum Input {
    Imu(usize, imu::Event),
    Gnss(gnss::Event),
}

pub struct Observation {
    input: Input,
    received: Instant,
}

/// A sample carried by an observation, with its original acquisition metadata.
#[derive(Clone, Copy)]
pub enum Measurement {
    Imu(usize, imu::ImuSample),
    Gnss(gnss::GnssFix),
}

impl Observation {
    pub fn measurement(&self) -> Option<Measurement> {
        match self.input {
            Input::Imu(index, imu::Event::Sample(sample)) => Some(Measurement::Imu(index, sample)),
            Input::Gnss(gnss::Event::Fix(fix)) => Some(Measurement::Gnss(fix)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SensorFault {
    Imu(usize, imu::DeviceError),
    Gnss(gnss::DeviceError),
}

/// One owner for the sessions and their readings. The caller supplies the
/// inbox, allowing sensor events to share its wait point with other inputs.
/// Session handles are allocated once on open to support heterogeneous devices.
pub struct ObservationService<const IMUS: usize> {
    values: Observations<IMUS>,
    imu: [Option<Box<dyn imu::Session + Send>>; IMUS],
    gnss: Option<Box<dyn gnss::Session + Send>>,
    stopping: bool,
}

impl<const IMUS: usize> ObservationService<IMUS> {
    pub fn new(imu_fresh_for: Duration, gnss_fresh_for: Option<Duration>) -> Self {
        crate::diagnostics::configured(IMUS, gnss_fresh_for.is_some());
        Self {
            values: Observations::new(imu_fresh_for, gnss_fresh_for),
            imu: std::array::from_fn(|_| None),
            gnss: None,
            stopping: false,
        }
    }

    pub fn start_imu<E: Send + 'static>(
        &mut self,
        index: usize,
        device: &'static impl imu::Device,
        sender: Sender<E>,
        mut wrap: impl FnMut(Observation) -> E + Send + 'static,
    ) -> Result<(), SensorFault> {
        self.start_imu_with(index, device, sender, move |event| Some(wrap(event)))
    }

    /// The callback runs on the acquisition task and can own its publication
    /// endpoint. Return `None` after publishing to skip the inbox.
    pub fn start_imu_with<E: Send + 'static>(
        &mut self,
        index: usize,
        device: &'static impl imu::Device,
        sender: Sender<E>,
        wrap: impl FnMut(Observation) -> Option<E> + Send + 'static,
    ) -> Result<(), SensorFault> {
        let Some(slot) = self.imu.get(index) else {
            return Err(SensorFault::Imu(index, imu::DeviceError::InvalidData));
        };
        if self.stopping || slot.is_some() || matches!(self.values.imu[index].latest, Latest::Fault)
        {
            return Err(SensorFault::Imu(index, imu::DeviceError::Busy));
        }
        match device.open_default(sink(sender, move |event| Input::Imu(index, event), wrap)) {
            Ok(session) => {
                self.imu[index] = Some(Box::new(session));
                Ok(())
            }
            Err(error) => {
                self.values.imu_failed(index);
                Err(SensorFault::Imu(index, error))
            }
        }
    }

    pub fn start_gnss<E: Send + 'static>(
        &mut self,
        device: &'static impl gnss::Device,
        sender: Sender<E>,
        mut wrap: impl FnMut(Observation) -> E + Send + 'static,
    ) -> Result<(), SensorFault> {
        self.start_gnss_with(device, sender, move |event| Some(wrap(event)))
    }

    /// The callback runs on the acquisition task and can own its publication
    /// endpoint. Return `None` after publishing to skip the inbox.
    pub fn start_gnss_with<E: Send + 'static>(
        &mut self,
        device: &'static impl gnss::Device,
        sender: Sender<E>,
        wrap: impl FnMut(Observation) -> Option<E> + Send + 'static,
    ) -> Result<(), SensorFault> {
        let Some(failed) = self
            .values
            .gnss
            .as_ref()
            .map(|source| matches!(source.latest, Latest::Fault))
        else {
            return Err(SensorFault::Gnss(gnss::DeviceError::Unsupported));
        };
        if self.stopping || self.gnss.is_some() || failed {
            return Err(SensorFault::Gnss(gnss::DeviceError::Busy));
        }
        match device.open(sink(sender, Input::Gnss, wrap)) {
            Ok(session) => {
                self.gnss = Some(Box::new(session));
                Ok(())
            }
            Err(error) => {
                self.values.gnss_failed();
                Err(SensorFault::Gnss(error))
            }
        }
    }

    pub fn observe(&mut self, observation: Observation) -> Option<SensorFault> {
        self.values.observe(&observation)
    }

    /// Take the active receiver's aiding client once. Its completion remains
    /// separate from observation health; optional aiding failure is not a
    /// sensor fault. Reconcile retained results on the caller's existing wake
    /// and deadline path, including when its observation callback filters events.
    pub fn take_gnss_aiding(&mut self) -> Option<gnss::AidingHandle> {
        self.gnss.as_mut()?.aiding()
    }

    /// Reconcile terminal results before publishing a snapshot, including
    /// faults whose notification could not be admitted to the inbox.
    pub fn reap_finished(&mut self, mut report: impl FnMut(SensorFault)) {
        for index in 0..IMUS {
            let slot = &mut self.imu[index];
            if slot.as_ref().is_some_and(|session| session.is_finished()) {
                let error = slot
                    .take()
                    .unwrap()
                    .join()
                    .err()
                    .unwrap_or(imu::DeviceError::Io);
                if self.values.imu_failed(index) {
                    report(SensorFault::Imu(index, error));
                }
            }
        }
        if self
            .gnss
            .as_ref()
            .is_some_and(|session| session.is_finished())
        {
            let error = self
                .gnss
                .take()
                .unwrap()
                .join()
                .err()
                .unwrap_or(gnss::DeviceError::Io);
            if self.values.gnss_failed() {
                report(SensorFault::Gnss(error));
            }
        }
    }

    pub fn snapshot(&self, now: Instant) -> Snapshot<IMUS> {
        self.values.snapshot(now)
    }

    /// Samples dropped while the corresponding sessions are active.
    pub fn dropped(&self) -> ([Option<u32>; IMUS], Option<u32>) {
        (
            std::array::from_fn(|index| self.imu[index].as_ref().map(|session| session.dropped())),
            self.gnss.as_ref().map(|session| session.dropped()),
        )
    }

    /// Request cancellation of every session before the caller joins any of its workers.
    pub fn request_stop(&mut self, mut report: impl FnMut(SensorFault)) {
        self.stopping = true;
        for (index, session) in self.imu.iter_mut().enumerate() {
            if let Some(error) = session
                .as_mut()
                .and_then(|session| session.request_stop().err())
            {
                report(SensorFault::Imu(index, error));
            }
        }
        if let Some(error) = self
            .gnss
            .as_mut()
            .and_then(|session| session.request_stop().err())
        {
            report(SensorFault::Gnss(error));
        }
    }

    /// Join every session after cancellation has been requested.
    pub fn join(&mut self, mut report: impl FnMut(SensorFault)) {
        for (index, slot) in self.imu.iter_mut().enumerate() {
            if let Some(session) = slot.as_mut() {
                let result = session.join();
                let finished = session.is_finished();
                if finished && result.is_err() {
                    // It may have completed just after a failed cancellation.
                    let _ = session.join();
                }
                if let Err(error) = result {
                    report(SensorFault::Imu(index, error));
                }
                if finished {
                    *slot = None;
                }
            }
        }
        if let Some(session) = self.gnss.as_mut() {
            let result = session.join();
            let finished = session.is_finished();
            if finished && result.is_err() {
                let _ = session.join();
            }
            if let Err(error) = result {
                report(SensorFault::Gnss(error));
            }
            if finished {
                self.gnss = None;
            }
        }
    }

    /// True only after all admitted sessions have finished and been joined.
    /// A failed cancellation can leave a session retained for another attempt.
    pub fn is_quiescent(&self) -> bool {
        self.imu.iter().all(Option::is_none) && self.gnss.is_none()
    }
}

fn sink<T: Copy, E>(
    sender: Sender<E>,
    input: impl Fn(T) -> Input,
    mut wrap: impl FnMut(Observation) -> Option<E> + Send + 'static,
) -> impl FnMut(T) -> DeliveryResult<T> {
    crate::inbox_sink(sender, move |value| {
        wrap(Observation {
            input: input(value),
            received: Instant::now(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use messaging::DeliveryError;
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    };

    #[test]
    fn observation_callback_can_own_mutable_state() {
        let (sender, inbox) = messaging::bounded(1);
        let mut calls = 0;
        let mut deliver = sink(sender, Input::Gnss, move |event| {
            calls += 1;
            (calls == 2).then_some(event)
        });
        deliver(gnss::Event::InvalidFrame).unwrap();
        assert!(matches!(
            inbox.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        deliver(gnss::Event::Failed(gnss::DeviceError::Io)).unwrap();
        let delivered = inbox.try_recv().unwrap();
        assert!(matches!(
            delivered.input,
            Input::Gnss(gnss::Event::Failed(gnss::DeviceError::Io))
        ));
    }

    #[test]
    fn fixed_satellites_retain_the_receivers_interval_and_terminal_state() {
        let (_, mut writer, [mut display, mut links]) =
            fixed_readers::<0>(Duration::ZERO, Duration::from_secs(3));
        let now = Instant::now();
        let report = gnss::SatelliteReport::new(4, 0, None, 10_000, 0, []);
        writer
            .record(&Observation {
                input: Input::Gnss(gnss::Event::Satellites(report)),
                received: now,
            })
            .unwrap();
        assert_eq!(links.snapshot(now).gnss, Some(Reading::Waiting));
        assert_eq!(
            display.satellites(now + Duration::from_secs(19)),
            Reading::Live(report)
        );
        assert_eq!(
            display.satellites(now + Duration::from_secs(20)),
            Reading::Stale
        );
        display.fail(SensorFault::Gnss(gnss::DeviceError::Io));
        assert_eq!(links.snapshot(now).gnss, Some(Reading::Fault));
        assert_eq!(display.satellites(now), Reading::Fault);
    }

    #[test]
    fn aiding_completion_does_not_create_or_refresh_an_observation() {
        let now = Instant::now();
        let observation = Observation {
            input: Input::Gnss(gnss::Event::AidingReady),
            received: now,
        };
        let mut values = Observations::<0>::new(Duration::ZERO, Some(Duration::from_secs(1)));
        assert_eq!(values.observe(&observation), None);
        assert_eq!(values.snapshot(now).gnss, Some(Reading::Waiting));
        let (_, mut writer, [mut reader, _]) =
            fixed_readers::<0>(Duration::ZERO, Duration::from_secs(1));
        assert!(matches!(writer.record(&observation), Ok(None)));
        assert_eq!(reader.snapshot(now).gnss, Some(Reading::Waiting));
        values.gnss_failed();
        assert_eq!(values.observe(&observation), None);
        assert_eq!(values.snapshot(now).gnss, Some(Reading::Fault));
    }

    struct TestImu(Arc<AtomicBool>, Arc<AtomicUsize>);

    impl imu::Session for TestImu {
        fn request_stop(&mut self) -> Result<(), imu::DeviceError> {
            Ok(())
        }

        fn join(&mut self) -> Result<(), imu::DeviceError> {
            self.1.fetch_add(1, Ordering::Relaxed);
            Err(imu::DeviceError::Io)
        }

        fn is_finished(&self) -> bool {
            self.0.load(Ordering::Acquire)
        }

        fn dropped(&self) -> u32 {
            1
        }
    }

    #[test]
    fn reaping_recovers_a_terminal_fault_with_no_inbox_capacity() {
        let mut service = ObservationService::<1>::new(Duration::from_millis(500), None);
        service.imu[0] = Some(Box::new(TestImu(
            Arc::new(AtomicBool::new(true)),
            Arc::new(AtomicUsize::new(0)),
        )));
        let (sender, inbox) = messaging::bounded(1);
        let mut deliver = sink(sender, |event| Input::Imu(0, event), Some);
        let sample = imu::ImuSample {
            sequence: 1,
            timestamp_us: 0,
            is_capture_time: false,
            sample_interval_us: 10_000,
            accel_mps2: [0.0; 3],
            gyro_rps: [0.0; 3],
        };
        deliver(imu::Event::Sample(sample)).unwrap();
        let failure = deliver(imu::Event::Failed(imu::DeviceError::Io)).unwrap_err();
        assert_eq!(failure.error, DeliveryError::Full);

        let mut faults = Vec::new();
        service.reap_finished(|fault| faults.push(fault));
        service.reap_finished(|fault| faults.push(fault));
        assert_eq!(faults, [SensorFault::Imu(0, imu::DeviceError::Io)]);
        assert!(service.observe(inbox.try_recv().unwrap()).is_none());
        assert_eq!(service.snapshot(Instant::now()).imu, [Reading::Fault]);
    }

    #[test]
    fn failed_join_retains_an_unfinished_session_but_retires_a_finished_fault() {
        let mut service = ObservationService::<1>::new(Duration::ZERO, None);
        let finished = Arc::new(AtomicBool::new(false));
        let joins = Arc::new(AtomicUsize::new(0));
        service.imu[0] = Some(Box::new(TestImu(finished.clone(), joins.clone())));
        service.join(|fault| assert_eq!(fault, SensorFault::Imu(0, imu::DeviceError::Io)));
        assert!(!service.is_quiescent());
        finished.store(true, Ordering::Release);
        service.join(|fault| assert_eq!(fault, SensorFault::Imu(0, imu::DeviceError::Io)));
        assert!(service.is_quiescent());
        assert_eq!(
            joins.load(Ordering::Relaxed),
            3,
            "finished error path must complete the join"
        );
    }

    #[test]
    fn no_fix_immediately_stales_both_readers_and_the_next_fix_recovers() {
        let freshness = Duration::from_secs(3);
        let mut values = Observations::<0>::new(Duration::ZERO, Some(freshness));
        let (_, mut writer, [mut display, mut links]) =
            fixed_readers::<0>(Duration::ZERO, freshness);
        let now = Instant::now();
        let fix = gnss::GnssFix {
            sequence: 1,
            timestamp_us: 0,
            is_capture_time: false,
            receiver_utc_ms: None,
            latitude_deg: 45.0,
            longitude_deg: -76.0,
            speed_mps: 0.0,
            course_rad: None,
            quality: None,
        };
        let recovered = gnss::GnssFix { sequence: 2, ..fix };
        for (event, expected) in [
            (gnss::Event::NoFix, Reading::Stale),
            (gnss::Event::AidingReady, Reading::Stale),
            (gnss::Event::Fix(fix), Reading::Live(fix)),
            (gnss::Event::NoFix, Reading::Stale),
            (gnss::Event::AidingReady, Reading::Stale),
            (gnss::Event::Fix(recovered), Reading::Live(recovered)),
            (gnss::Event::Failed(gnss::DeviceError::Io), Reading::Fault),
            (gnss::Event::AidingReady, Reading::Fault),
            (gnss::Event::NoFix, Reading::Fault),
        ] {
            let observation = Observation {
                input: Input::Gnss(event),
                received: now,
            };
            values.observe(&observation);
            let _ = writer.record(&observation);
            assert_eq!(values.snapshot(now).gnss, Some(expected));
            assert_eq!(display.snapshot(now).gnss, Some(expected));
            assert_eq!(links.snapshot(now).gnss, Some(expected));
        }
    }

    #[test]
    fn fixed_readers_poll_independently_and_faults_survive_a_full_inbox() {
        let ([mut writer], _, [mut display, mut links]) =
            fixed_readers(Duration::from_millis(500), Duration::ZERO);
        let now = Instant::now();
        assert_eq!(display.snapshot(now).imu, [Reading::Waiting]);
        let (sender, inbox) = messaging::bounded(1);
        let pending = sender.clone();
        let mut deliver = sink(
            sender,
            |event| Input::Imu(0, event),
            move |event| writer.record(&event).is_err().then_some(event),
        );
        let sample = imu::ImuSample {
            sequence: 1,
            timestamp_us: 0,
            is_capture_time: false,
            sample_interval_us: 10_000,
            accel_mps2: [0.0; 3],
            gyro_rps: [0.0; 3],
        };
        deliver(imu::Event::Sample(sample)).unwrap();
        assert_eq!(
            display.snapshot(Instant::now()).imu,
            [Reading::Live(sample)]
        );
        let second = imu::ImuSample {
            sequence: 2,
            ..sample
        };
        deliver(imu::Event::Sample(second)).unwrap();
        assert_eq!(links.snapshot(Instant::now()).imu, [Reading::Live(second)]);
        assert!(matches!(
            inbox.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        // Fill the display inbox just before the fault arrives.
        pending
            .try_send(Observation {
                input: Input::Gnss(gnss::Event::InvalidFrame),
                received: Instant::now(),
            })
            .ok()
            .unwrap();
        let fault = deliver(imu::Event::Failed(imu::DeviceError::Io)).unwrap_err();
        assert_eq!(fault.error, DeliveryError::Full);
        assert_eq!(display.snapshot(Instant::now()).imu, [Reading::Fault]);
        deliver(imu::Event::Sample(sample)).unwrap();
        assert_eq!(links.snapshot(Instant::now()).imu, [Reading::Fault]);
    }

    #[test]
    fn one_imu_can_run_without_gnss_and_faults_survive_late_samples() {
        let freshness = Duration::from_millis(500);
        let time = Instant::now();
        let mut observations = Observations::<1>::new(freshness, None);
        assert_eq!(observations.snapshot(time).gnss, None);
        assert!(!observations.gnss_failed());
        assert_eq!(observations.snapshot(time).imu, [Reading::Waiting]);

        let sample = imu::ImuSample {
            sequence: 4,
            timestamp_us: 0,
            is_capture_time: false,
            sample_interval_us: 10_000,
            accel_mps2: [0.0, 0.0, 9.8],
            gyro_rps: [0.0; 3],
        };
        observations.imu_sample(0, sample, time);
        assert_eq!(observations.snapshot(time).imu, [Reading::Live(sample)]);
        assert_eq!(
            observations.snapshot(time + freshness).imu,
            [Reading::Stale]
        );

        assert!(observations.imu_failed(0));
        observations.imu_sample(0, sample, time + freshness);
        assert!(!observations.imu_failed(0));
        assert_eq!(
            observations.snapshot(time + freshness).imu,
            [Reading::Fault]
        );
    }
}
