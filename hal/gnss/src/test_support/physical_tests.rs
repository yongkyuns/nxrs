//! Production static ownership with fake task-context UART/protocol operations.
use super::physical::{Instance, Serial};
use crate::aiding::{
    Aid, Artifact, ArtifactCapabilities, Capabilities, FormatId, Outcome, Product, SubmitError,
    TimeAid,
};
use crate::{Device, DeviceError, Session};
use peripheral::gnss::aiding::Progress;
use peripheral::gnss::{Error, Measurement, Receiver, Report};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};
static SERIAL: Mutex<()> = Mutex::new(());
static FAIL_CONFIG: AtomicBool = AtomicBool::new(false);
static FAIL_READ: AtomicBool = AtomicBool::new(false);
static RECEIVER_BAUD: AtomicU32 = AtomicU32::new(0);
static BAUD_CHANGE_COUNT: AtomicU32 = AtomicU32::new(0);
static REJECT_BAUD_CHANGE: AtomicBool = AtomicBool::new(false);
#[derive(Clone, Copy, PartialEq, Eq)]
enum Input {
    Fix,
    Silent,
    Invalid,
    NoFix,
    RepeatedNoFix,
    AlternatingNoFix,
    LateSplit,
}
static INPUT_MODE: Mutex<Input> = Mutex::new(Input::Fix);
static FAIL_RESTORE: AtomicBool = AtomicBool::new(false);
static HOLD_AID: AtomicBool = AtomicBool::new(false);
static ARTIFACT_WAITING: AtomicBool = AtomicBool::new(false);
static ARTIFACT_CANCELLED: AtomicBool = AtomicBool::new(false);
const ARTIFACT_FORMAT: FormatId = FormatId(*b"PHY2");
struct Source {
    io: Serial,
    epoch: u64,
    aiding: bool,
    artifacts: bool,
    pending: bool,
}
impl AsRef<Serial> for Source {
    fn as_ref(&self) -> &Serial {
        &self.io
    }
}
impl AsMut<Serial> for Source {
    fn as_mut(&mut self) -> &mut Serial {
        &mut self.io
    }
}
impl Receiver for Source {
    fn uart_bootstrap_baud(&self) -> Option<u32> {
        (RECEIVER_BAUD.load(Ordering::Relaxed) != 0).then_some(38_400)
    }
    fn query_uart_baud(&mut self, _: Instant) -> Result<u32, Error> {
        let baud = RECEIVER_BAUD.load(Ordering::Relaxed);
        if baud == super::ffi::CONFIGURED_BAUD.load(Ordering::Relaxed) {
            Ok(baud)
        } else {
            Err(Error::Timeout)
        }
    }
    fn request_uart_baud(&mut self, baud: u32, _: Instant) -> Result<(), Error> {
        assert_eq!(self.query_uart_baud(Instant::now()), Ok(38_400));
        BAUD_CHANGE_COUNT.fetch_add(1, Ordering::Relaxed);
        if !REJECT_BAUD_CHANGE.load(Ordering::Relaxed) {
            RECEIVER_BAUD.store(baud, Ordering::Relaxed);
        }
        Ok(())
    }
    fn aiding_capabilities(&self) -> Capabilities {
        Capabilities {
            time: self.aiding,
            position: false,
            artifact: self.artifacts.then_some(ArtifactCapabilities {
                format: ARTIFACT_FORMAT,
                live: true,
                predicted: true,
                max_bytes: 8,
            }),
        }
    }
    fn begin_aiding(&mut self, aid: Aid, now_us: u64, _: Instant) -> Result<(), SubmitError> {
        aid.validate(now_us)?;
        self.pending = true;
        Ok(())
    }
    fn begin_artifact(
        &mut self,
        artifact: Artifact,
        time: TimeAid,
        now_us: u64,
        _: Instant,
    ) -> Result<(), SubmitError> {
        time.at(now_us)?;
        assert_eq!(artifact.format, ARTIFACT_FORMAT);
        assert_eq!(&*artifact.data, &[9, 2, 7]);
        self.pending = true;
        Ok(())
    }
    fn advance_aiding(&mut self, now: Instant, _: u64) -> Result<Progress, Error> {
        if HOLD_AID.load(Ordering::Acquire) {
            if self.artifacts {
                ARTIFACT_WAITING.store(true, Ordering::Release);
                Ok(Progress::WaitingUntil(now + Duration::from_secs(60)))
            } else {
                Ok(Progress::AwaitingAck)
            }
        } else {
            assert!(self.pending);
            self.pending = false;
            Ok(Progress::Complete(Ok(if self.artifacts {
                Outcome::Unconfirmed
            } else {
                Outcome::Accepted
            })))
        }
    }
    fn cancel_aiding(&mut self) -> Result<(), Error> {
        if self.artifacts && self.pending {
            ARTIFACT_CANCELLED.store(true, Ordering::Release);
        }
        self.pending = false;
        Ok(())
    }
    fn configure(&mut self, _: Instant) -> Result<Duration, Error> {
        if FAIL_CONFIG.swap(false, Ordering::AcqRel) {
            Err(Error::Io)
        } else {
            Ok(Duration::from_millis(100))
        }
    }
    fn restore(&mut self, _: Instant) -> Result<(), Error> {
        if FAIL_RESTORE.swap(false, Ordering::AcqRel) {
            Err(Error::Io)
        } else {
            Ok(())
        }
    }
    fn read_available(
        &mut self,
        mut emit: impl FnMut(Result<Report<'_>, Error>),
    ) -> Result<(), Error> {
        if FAIL_READ.swap(false, Ordering::AcqRel) {
            return Err(Error::Io);
        }
        let input = *INPUT_MODE.lock().unwrap();
        match input {
            Input::Silent => return Ok(()),
            Input::Invalid => {
                emit(Err(Error::InvalidData));
                return Ok(());
            }
            Input::NoFix | Input::RepeatedNoFix | Input::AlternatingNoFix => {
                match input {
                    Input::NoFix => self.epoch += 1,
                    Input::AlternatingNoFix => self.epoch = if self.epoch == 1 { 2 } else { 1 },
                    _ => {}
                }
                emit(Ok(Report::NoFix {
                    epoch_ms: self.epoch,
                }));
                return Ok(());
            }
            Input::LateSplit if self.epoch == 0 => {
                // Model a worker dispatched late with only a partial report
                // in the first bounded read.
                std::thread::sleep(Duration::from_millis(1_100));
                self.epoch = 1;
                return Ok(());
            }
            Input::Fix | Input::LateSplit => {}
        }
        self.epoch += 1;
        emit(Ok(Report::Fix(Measurement {
            epoch_ms: self.epoch,
            receiver_utc_ms: None,
            latitude_deg: 1.0,
            longitude_deg: 2.0,
            altitude_m: None,
            velocity_ned_mps: None,
            speed_mps: 0.0,
            course_rad: None,
            quality: None,
        })));
        Ok(())
    }
}
fn instance(id: &'static str) -> &'static Instance<Source> {
    Box::leak(Box::new(Instance::new(
        id,
        "/dev/null",
        38400,
        |io| Source {
            io,
            epoch: 0,
            aiding: false,
            artifacts: false,
            pending: false,
        },
    )))
}

#[test]
fn fast_uart_negotiates_factory_speed_verifies_readback_and_reopens() {
    let _serial = SERIAL.lock().unwrap();
    let device = Box::leak(Box::new(Instance::new(
        "fast-uart",
        "/dev/null",
        921_600,
        |io| Source {
            io,
            epoch: 0,
            aiding: false,
            artifacts: false,
            pending: false,
        },
    )));
    RECEIVER_BAUD.store(38_400, Ordering::Relaxed);
    BAUD_CHANGE_COUNT.store(0, Ordering::Relaxed);
    REJECT_BAUD_CHANGE.store(true, Ordering::Relaxed);
    let failed = device.open(|_| Ok(()));
    assert!(matches!(failed, Err(DeviceError::Timeout)));
    REJECT_BAUD_CHANGE.store(false, Ordering::Relaxed);
    let mut first = device.open(|_| Ok(())).unwrap();
    assert_eq!(RECEIVER_BAUD.load(Ordering::Relaxed), 921_600);
    first.join().unwrap();
    let mut second = device.open(|_| Ok(())).unwrap();
    second.join().unwrap();
    assert_eq!(BAUD_CHANGE_COUNT.load(Ordering::Relaxed), 2);
    RECEIVER_BAUD.store(0, Ordering::Relaxed);
}
fn aiding_instance() -> &'static Instance<Source> {
    Box::leak(Box::new(Instance::new(
        "aided",
        "/dev/null",
        38400,
        |io| Source {
            io,
            epoch: 0,
            aiding: true,
            artifacts: false,
            pending: false,
        },
    )))
}
fn artifact_instance() -> &'static Instance<Source> {
    Box::leak(Box::new(Instance::new(
        "artifact-only",
        "/dev/null",
        38400,
        |io| Source {
            io,
            epoch: 0,
            aiding: false,
            artifacts: true,
            pending: false,
        },
    )))
}
fn time_hint() -> Aid {
    Aid::Time(TimeAid {
        unix_time_ms: 1_800_000_000_000,
        observed_at_us: crate::monotonic_us(),
        uncertainty: Duration::from_millis(20),
        max_age: Duration::from_secs(60),
        drift_ppm: 20,
    })
}
#[test]
fn canonical_alias_busy_independent_instances_and_joined_reopen() {
    let _lock = SERIAL.lock().unwrap();
    let (a, b) = (instance("a"), instance("b"));
    let mut first = a.open(|_| Ok(())).unwrap();
    assert!(matches!(a.open(|_| Ok(())), Err(DeviceError::Busy)));
    let mut second = b.open(|_| Ok(())).unwrap();
    first.join().unwrap();
    second.join().unwrap();
    a.open(|_| Ok(())).unwrap().join().unwrap();
}
#[test]
fn setup_rollback_and_fault_are_scoped_to_one_device() {
    let _lock = SERIAL.lock().unwrap();
    let (a, b) = (instance("a"), instance("b"));
    FAIL_CONFIG.store(true, Ordering::Release);
    assert!(matches!(a.open(|_| Ok(())), Err(DeviceError::Io)));
    a.open(|_| Ok(())).unwrap().join().unwrap();
    super::events::FAIL_PIPE.store(true, Ordering::Release);
    assert!(matches!(a.open(|_| Ok(())), Err(DeviceError::Io)));
    let mut session = a.open(|_| Ok(())).unwrap();
    FAIL_RESTORE.store(true, Ordering::Release);
    assert_eq!(session.join(), Err(DeviceError::Io));
    assert!(matches!(a.open(|_| Ok(())), Err(DeviceError::Io)));
    let mut session = b.open(|_| Ok(())).unwrap();
    super::ffi::FAIL_RESTORE.store(true, Ordering::Release);
    assert_eq!(session.join(), Err(DeviceError::Io));
    assert!(matches!(b.open(|_| Ok(())), Err(DeviceError::Io)));
}
#[test]
fn ownership_outlives_sink_destructor_and_dropped_session() {
    let _lock = SERIAL.lock().unwrap();
    let device = instance("retirement");
    struct Sink(&'static Instance<Source>, std::sync::mpsc::SyncSender<()>);
    impl Drop for Sink {
        fn drop(&mut self) {
            assert!(matches!(self.0.open(|_| Ok(())), Err(DeviceError::Busy)));
            self.1.send(()).unwrap();
        }
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let sink = Sink(device, tx);
    let session = device
        .open(move |_| {
            let _ = &sink;
            Ok(())
        })
        .unwrap();
    drop(session);
    rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match device.open(|_| Ok(())) {
            Ok(mut session) => {
                session.join().unwrap();
                break;
            }
            Err(DeviceError::Busy) => {
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
            Err(e) => panic!("unexpected {e:?}"),
        }
    }
}

#[test]
fn terminal_backpressure_retains_the_device_until_join() {
    let _lock = SERIAL.lock().unwrap();
    let device = instance("terminal");
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    FAIL_READ.store(true, Ordering::Release);
    let mut session = device
        .open(move |event| {
            assert!(matches!(event, crate::Event::Failed(DeviceError::Io)));
            let _ = tx.try_send(());
            Err(crate::Rejected {
                value: event,
                error: crate::DeliveryError::Full,
            })
        })
        .unwrap();
    rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(matches!(device.open(|_| Ok(())), Err(DeviceError::Busy)));
    assert_eq!(session.join(), Err(DeviceError::Io));
    device.open(|_| Ok(())).unwrap().join().unwrap();
}

#[test]
fn alternating_old_epochs_cannot_keep_navigation_progress_alive() {
    let _lock = SERIAL.lock().unwrap();
    let device = instance("repeated-epochs");
    *INPUT_MODE.lock().unwrap() = Input::AlternatingNoFix;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let mut session = device
        .open(move |event| {
            if let crate::Event::Failed(error) = event {
                tx.try_send(error).unwrap();
            }
            Ok(())
        })
        .unwrap();
    let result = rx.recv_timeout(Duration::from_secs(3));
    if result.is_err() {
        session.request_stop().unwrap();
        let _ = session.join();
    }
    assert_eq!(result.unwrap(), DeviceError::ReportTimeout);
    assert_eq!(session.join(), Err(DeviceError::ReportTimeout));

    // A joined reopen has no epoch history and can accept a new boot clock.
    *INPUT_MODE.lock().unwrap() = Input::Fix;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let mut session = device
        .open(move |event| {
            let _ = tx.try_send(event);
            Ok(())
        })
        .unwrap();
    assert!(matches!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), crate::Event::Fix(fix) if fix.sequence == 1));
    session.join().unwrap();
}

#[test]
fn navigation_progress_distinguishes_no_fix_silence_and_invalid_frames() {
    let _lock = SERIAL.lock().unwrap();
    let device = instance("progress");
    let (tx, rx) = std::sync::mpsc::sync_channel(4);
    *INPUT_MODE.lock().unwrap() = Input::NoFix;
    let mut session = device
        .open(move |event| match tx.try_send(event) {
            Ok(()) => Ok(()),
            Err(std::sync::mpsc::TrySendError::Full(value)) => Err(crate::Rejected {
                value,
                error: crate::DeliveryError::Full,
            }),
            Err(std::sync::mpsc::TrySendError::Disconnected(value)) => Err(crate::Rejected {
                value,
                error: crate::DeliveryError::Closed,
            }),
        })
        .unwrap();
    // The fixture's advertised cadence has a one-second progress window.
    // Keep a no-fix stream alive beyond that window, independent of sink pressure.
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        crate::Event::NoFix
    );
    std::thread::sleep(Duration::from_millis(1100));
    assert!(!session.is_finished());
    // Freeze the navigation epoch. Repeated valid-looking frames must not
    // renew progress. The existing terminal delivery path survives a full sink.
    *INPUT_MODE.lock().unwrap() = Input::RepeatedNoFix;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
        {
            crate::Event::NoFix => {}
            crate::Event::Failed(error) => {
                assert_eq!(error, DeviceError::ReportTimeout);
                break;
            }
            event => panic!("unexpected event: {event:?}"),
        }
    }
    assert_eq!(session.join(), Err(DeviceError::ReportTimeout));
    for (mode, expected) in [
        (Input::Silent, DeviceError::ReportTimeout),
        (Input::Invalid, DeviceError::InvalidData),
    ] {
        *INPUT_MODE.lock().unwrap() = mode;
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let mut session = device
            .open(move |event| {
                if let crate::Event::Failed(error) = event {
                    tx.send(error).unwrap();
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(rx.recv_timeout(Duration::from_secs(3)).unwrap(), expected);
        assert_eq!(session.join(), Err(expected));
    }
    *INPUT_MODE.lock().unwrap() = Input::LateSplit;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let mut session = device
        .open(move |event| {
            let _ = tx.try_send(event);
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(3)).unwrap(),
        crate::Event::Fix(_)
    ));
    session.join().unwrap();

    *INPUT_MODE.lock().unwrap() = Input::Silent;
    FAIL_RESTORE.store(true, Ordering::Release);
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let mut session = device
        .open(move |event| {
            if let crate::Event::Failed(error) = event {
                tx.send(error).unwrap();
            }
            Ok(())
        })
        .unwrap();
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(3)).unwrap(),
        DeviceError::ReportTimeout
    );
    assert_eq!(session.join(), Err(DeviceError::ReportTimeout));
    *INPUT_MODE.lock().unwrap() = Input::Fix;
    assert!(matches!(device.open(|_| Ok(())), Err(DeviceError::Io)));
}

#[test]
fn aiding_result_survives_full_sink_while_fixes_continue_and_reopen_is_isolated() {
    let _lock = SERIAL.lock().unwrap();
    let device = aiding_instance();
    let fixes = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let produced = fixes.clone();
    let (ready, received) = std::sync::mpsc::sync_channel(1);
    let mut session = device
        .open(move |event| {
            match event {
                crate::Event::Fix(_) => {
                    produced.fetch_add(1, Ordering::Relaxed);
                }
                crate::Event::AidingReady => {
                    let _ = ready.try_send(());
                }
                crate::Event::Failed(error) => panic!("aiding is not a receiver fault: {error:?}"),
                _ => {}
            }
            Err(crate::Rejected {
                value: event,
                error: crate::DeliveryError::Full,
            })
        })
        .unwrap();
    let mut handle = session.aiding().unwrap();
    assert!(session.aiding().is_none());
    assert_eq!(
        handle.capabilities(),
        Capabilities {
            time: true,
            position: false,
            artifact: None,
        }
    );
    handle.try_submit(time_hint()).unwrap();
    received.recv_timeout(Duration::from_secs(1)).unwrap();
    let completion = handle.try_completion().unwrap();
    assert_eq!(completion, Ok(Outcome::Accepted));
    let before = fixes.load(Ordering::Relaxed);
    let deadline = Instant::now() + Duration::from_secs(1);
    while fixes.load(Ordering::Relaxed) == before {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    session.request_stop().unwrap();
    assert_eq!(handle.try_submit(time_hint()), Err(SubmitError::Stopped));
    session.join().unwrap();
    let mut reopened = device.open(|_| Ok(())).unwrap();
    assert!(reopened.aiding().is_some());
    assert_eq!(handle.try_submit(time_hint()), Err(SubmitError::Stopped));
    reopened.join().unwrap();
}

#[test]
fn stop_cancels_an_admitted_hint_without_terminating_the_receiver_as_failed() {
    let _lock = SERIAL.lock().unwrap();
    let device = aiding_instance();
    HOLD_AID.store(true, Ordering::Release);
    let mut session = device
        .open(|event| {
            assert!(!matches!(event, crate::Event::Failed(_)));
            Ok(())
        })
        .unwrap();
    let mut handle = session.aiding().unwrap();
    handle.try_submit(time_hint()).unwrap();
    session.request_stop().unwrap();
    session.join().unwrap();
    assert_eq!(handle.try_completion(), Some(Ok(Outcome::Cancelled)));
    HOLD_AID.store(false, Ordering::Release);
    device.open(|_| Ok(())).unwrap().join().unwrap();
}

#[test]
fn artifact_only_receiver_retains_results_and_stop_cancels_a_paced_transfer() {
    let _lock = SERIAL.lock().unwrap();
    let device = artifact_instance();
    let fixes = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let produced = fixes.clone();
    let (ready, received) = std::sync::mpsc::sync_channel(1);
    let mut session = device
        .open(move |event| {
            match event {
                crate::Event::Fix(_) => {
                    produced.fetch_add(1, Ordering::Relaxed);
                }
                crate::Event::AidingReady => {
                    let _ = ready.try_send(());
                }
                crate::Event::Failed(error) => {
                    panic!("artifact is not a receiver fault: {error:?}")
                }
                _ => {}
            }
            Err(crate::Rejected {
                value: event,
                error: crate::DeliveryError::Full,
            })
        })
        .unwrap();
    let mut handle = session.aiding().unwrap();
    let capabilities = handle.capabilities();
    assert!(!capabilities.time && !capabilities.position);
    assert_eq!(capabilities.artifact.unwrap().format, ARTIFACT_FORMAT);
    let artifact = || Artifact {
        format: ARTIFACT_FORMAT,
        product: Product::Predicted,
        data: vec![9, 2, 7].into_boxed_slice(),
    };
    let time = || match time_hint() {
        Aid::Time(time) => time,
        _ => unreachable!(),
    };
    handle.try_submit_artifact(artifact(), time()).unwrap();
    received.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(handle.try_completion(), Some(Ok(Outcome::Unconfirmed)));

    HOLD_AID.store(true, Ordering::Release);
    ARTIFACT_WAITING.store(false, Ordering::Release);
    ARTIFACT_CANCELLED.store(false, Ordering::Release);
    handle.try_submit_artifact(artifact(), time()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    while !ARTIFACT_WAITING.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    let before = fixes.load(Ordering::Relaxed);
    while fixes.load(Ordering::Relaxed) == before {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    session.request_stop().unwrap();
    session.join().unwrap();
    assert!(ARTIFACT_CANCELLED.load(Ordering::Acquire));
    assert_eq!(handle.try_completion(), Some(Ok(Outcome::Cancelled)));
    let rejected = artifact();
    let pointer = rejected.data.as_ptr();
    let (error, returned) = handle.try_submit_artifact(rejected, time()).unwrap_err();
    assert_eq!(error, SubmitError::Stopped);
    assert_eq!(returned.data.as_ptr(), pointer);
    HOLD_AID.store(false, Ordering::Release);
    let mut reopened = device.open(|_| Ok(())).unwrap();
    assert!(reopened.aiding().is_some());
    reopened.join().unwrap();
}
