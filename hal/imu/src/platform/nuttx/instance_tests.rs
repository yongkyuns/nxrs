//! Device state and storage tests, with normalized test sensors.
use super::{events, test_support};
use crate::{AppliedConfig, Config, Device, DeviceError, Event, Session};
use peripheral::imu::{Buffering, Error, Imu, Measurement};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

struct Control {
    fail: AtomicBool,
    fail_stop: AtomicBool,
    calls: AtomicUsize,
    drops: AtomicUsize,
}
impl Control {
    const fn new() -> Self {
        Self {
            fail: AtomicBool::new(false),
            fail_stop: AtomicBool::new(false),
            calls: AtomicUsize::new(0),
            drops: AtomicUsize::new(0),
        }
    }
}
struct Sensor<const MODEL: u8>(&'static Control);
impl<const MODEL: u8> Imu for Sensor<MODEL> {
    const DEFAULT: Config = Config {
        min_rate_millihz: 100_000,
        max_rate_millihz: 100_000,
        accel_range_g: 4,
        gyro_range_dps: 2000,
        max_delivery_interval_us: 10_000,
    };
    const BUFFERING: Buffering = Buffering::Fifo;
    const TEMPERATURE_SUPPORTED: bool = true;
    type Settings = ();
    fn resolve(config: Config) -> Result<((), AppliedConfig), Error> {
        peripheral::imu::select_rate(config, [50_000, 100_000], core::convert::identity)
            .map(|(_, applied)| ((), applied))
    }
    fn read_available(
        &mut self,
        _: impl FnMut() -> u64,
        mut emit: impl FnMut(Measurement) -> bool,
    ) -> Result<Option<usize>, Error> {
        if self.0.fail.load(Ordering::Acquire) {
            return Err(Error::Io);
        }
        let count = self.0.calls.fetch_add(1, Ordering::Relaxed);
        Ok(emit(Measurement {
            capture_us: None,
            accel_mps2: [MODEL as f32, count as f32, 9.81],
            gyro_rps: [0.; 3],
        })
        .then_some(1))
    }
    fn stop(&mut self) -> Result<(), Error> {
        if self.0.fail_stop.load(Ordering::Acquire) {
            Err(Error::Io)
        } else {
            Ok(())
        }
    }
    fn enable_temperature(&mut self) -> Result<(), Error> {
        Ok(())
    }
    fn temperature_c(&mut self) -> Result<f32, Error> {
        if MODEL == 3 {
            Err(Error::Io)
        } else {
            Ok(23.0 + f32::from(MODEL))
        }
    }
}
impl<const MODEL: u8> Drop for Sensor<MODEL> {
    fn drop(&mut self) {
        self.0.drops.fetch_add(1, Ordering::Release);
    }
}
fn construct<const MODEL: u8>(control: &'static Control, _: ()) -> Result<Sensor<MODEL>, Error> {
    Ok(Sensor(control))
}
type Instance<const MODEL: u8> = super::Instance<Sensor<MODEL>, &'static Control>;
static A_CONTROL: Control = Control::new();
static B_CONTROL: Control = Control::new();
static C_CONTROL: Control = Control::new();
static A: Instance<0> = Instance::new("front", None, |_| Ok(&A_CONTROL), construct);
static B: Instance<0> = Instance::new("backup", None, |_| Ok(&B_CONTROL), construct);
static C: Instance<1> = Instance::new("auxiliary", None, |_| Ok(&C_CONTROL), construct);

#[test]
fn temperature_recording_uses_the_same_exclusive_acquisition() {
    let _serial = test_support::periodic_fixture();
    static CONTROL: Control = Control::new();
    static DEVICE: Instance<2> = Instance::new("temperature", None, |_| Ok(&CONTROL), construct);
    let (send, receive) = mpsc::channel();
    let (mut session, applied) = DEVICE
        .open_with_temperature(DEVICE.default_config().unwrap(), move |event| {
            send.send(event).unwrap();
            Ok(())
        })
        .unwrap();
    assert_eq!(applied.rate_millihz, 100_000);
    assert_eq!(
        DEVICE.open_default(|_| Ok(())).err(),
        Some(DeviceError::Busy)
    );
    // The fake FIFO emits one sample per host wake, so scheduler delays do
    // not model the hardware's sample rate. Check delivered motion continuity
    // and interleaving independently of the temperature deadline.
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut motion = 0;
    let mut first_motion_us = None;
    let mut last_motion_us = 0;
    let mut temperatures = Vec::with_capacity(2);
    while motion < 100 || temperatures.len() < 2 {
        assert!(
            Instant::now() < deadline,
            "acquisition made insufficient progress"
        );
        match receive
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
        {
            Event::Sample(sample) => {
                motion += 1;
                assert_eq!(sample.sequence, motion);
                first_motion_us.get_or_insert(sample.timestamp_us);
                last_motion_us = sample.timestamp_us;
            }
            Event::Temperature(reading) if temperatures.len() < 2 => {
                assert!(reading.timestamp_us >= last_motion_us);
                assert!(reading.timestamp_us <= acquisition::monotonic_us());
                temperatures.push((reading, motion));
            }
            Event::Temperature(_) => {}
            Event::Failed(error) => panic!("acquisition failed: {error:?}"),
        }
    }
    let (first, first_motion) = temperatures[0];
    let (second, second_motion) = temperatures[1];
    assert_eq!(first.sequence, 1);
    assert_eq!(second.sequence, 2);
    assert_eq!(first.temperature_c, Ok(25.0));
    assert_eq!(second.temperature_c, Ok(25.0));
    // Sampling stays on absolute deadlines while timestamps report actual reads.
    // The deterministic Sampler test checks exact cadence; host scheduling can
    // shift adjacent timestamps without changing the sampling schedule.
    let started_us = first_motion_us.unwrap();
    assert!(first.timestamp_us >= started_us + 1_000_000);
    assert!(second.timestamp_us >= started_us + 2_000_000);
    assert!(second.timestamp_us > first.timestamp_us);
    assert!(first_motion > 0 && second_motion > first_motion);
    session.join().unwrap();
    DEVICE.open_default(|_| Ok(())).unwrap().join().unwrap();
}

#[test]
fn temperature_read_failure_preserves_motion_acquisition() {
    let _serial = test_support::periodic_fixture();
    static CONTROL: Control = Control::new();
    static DEVICE: Instance<3> =
        Instance::new("temperature-fault", None, |_| Ok(&CONTROL), construct);
    let (sender, receiver) = mpsc::sync_channel(2);
    let (mut session, _) = DEVICE
        .open_with_temperature(DEVICE.default_config().unwrap(), move |event| {
            if let Event::Temperature(reading) = event {
                sender.try_send(reading).unwrap();
            }
            Ok(())
        })
        .unwrap();
    let reading = receiver.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(reading.temperature_c.is_err());
    let before = CONTROL.calls.load(Ordering::Acquire);
    receiver.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(CONTROL.calls.load(Ordering::Acquire) > before);
    session.join().unwrap();
}

fn primary() -> &'static impl Device {
    &A
}
fn navigation() -> &'static impl Device {
    &A
}

fn concurrent(left: &'static impl Device, right: &'static impl Device) {
    let (send, recv) = mpsc::channel();
    let other = send.clone();
    let mut first = left
        .open_default(move |event| {
            send.send((0, event)).unwrap();
            Ok(())
        })
        .unwrap();
    let mut config = right.default_config().unwrap();
    config.min_rate_millihz = 50_000;
    config.max_rate_millihz = 50_000;
    config.max_delivery_interval_us = 20_000;
    let (mut second, applied) = right
        .open(config, move |event| {
            other.send((1, event)).unwrap();
            Ok(())
        })
        .unwrap();
    assert_eq!(applied.rate_millihz, 50_000);
    let mut seen = [false; 2];
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !seen.iter().all(|value| *value) {
        assert!(
            std::time::Instant::now() < deadline,
            "both devices must emit"
        );
        let (id, event) = recv.recv_timeout(Duration::from_secs(2)).unwrap();
        let Event::Sample(sample) = event else {
            panic!("unexpected fault")
        };
        assert_eq!(
            sample.sample_interval_us,
            if id == 0 { 10_000 } else { 20_000 }
        );
        seen[id] = true;
    }
    assert_eq!(
        navigation().open_default(|_| Ok(())).err(),
        Some(DeviceError::Busy)
    );
    first.join().unwrap();
    second.join().unwrap();
}

#[test]
fn aliases_same_model_and_mixed_devices_have_independent_storage_and_faults() {
    let _serial = test_support::periodic_fixture();
    assert_eq!(
        primary() as *const _ as *const (),
        navigation() as *const _ as *const ()
    );
    concurrent(primary(), &B);
    concurrent(primary(), &C);
    assert_eq!(
        (
            A_CONTROL.drops.load(Ordering::Acquire),
            B_CONTROL.drops.load(Ordering::Acquire),
            C_CONTROL.drops.load(Ordering::Acquire)
        ),
        (2, 1, 1)
    );
    C_CONTROL.fail_stop.store(true, Ordering::Release);
    let mut poisoned = C.open_default(|_| Ok(())).unwrap();
    assert_eq!(poisoned.join(), Err(DeviceError::Io));
    assert_eq!(C.open_default(|_| Ok(())).err(), Some(DeviceError::Io));
    A.open_default(|_| Ok(())).unwrap().join().unwrap();
    B.open_default(|_| Ok(())).unwrap().join().unwrap();
}

static RETIRING_CONTROL: Control = Control::new();
static RETIRING: Instance<0> =
    Instance::new("retiring", None, |_| Ok(&RETIRING_CONTROL), construct);
#[test]
fn terminal_backpressure_and_dropped_session_keep_the_instance_owned() {
    let _serial = test_support::periodic_fixture();
    use std::sync::Arc;
    events::FAIL_PIPE.with(|fail| fail.set(true));
    assert_eq!(
        RETIRING.open_default(|_| Ok(())).err(),
        Some(DeviceError::Io)
    );
    assert_eq!(RETIRING_CONTROL.drops.load(Ordering::Acquire), 1);
    RETIRING_CONTROL.drops.store(0, Ordering::Release);
    let release = Arc::new(AtomicBool::new(false));
    let observed = Arc::new(AtomicBool::new(false));
    let allow = release.clone();
    let delivered = observed.clone();
    RETIRING_CONTROL.fail.store(true, Ordering::Release);
    let mut session = RETIRING
        .open_default(move |event| {
            assert_eq!(event, Event::Failed(DeviceError::Io));
            delivered.store(true, Ordering::Release);
            if allow.load(Ordering::Acquire) {
                Ok(())
            } else {
                Err(messaging::Rejected {
                    value: event,
                    error: messaging::DeliveryError::Full,
                })
            }
        })
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !observed.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert!(observed.load(Ordering::Acquire));
    assert_eq!(
        RETIRING.open_default(|_| Ok(())).err(),
        Some(DeviceError::Busy)
    );
    assert_eq!(RETIRING_CONTROL.drops.load(Ordering::Acquire), 0);
    release.store(true, Ordering::Release);
    assert_eq!(session.join(), Err(DeviceError::Io));
    assert_eq!(RETIRING_CONTROL.drops.load(Ordering::Acquire), 1);
    RETIRING_CONTROL.fail.store(false, Ordering::Release);
    RETIRING.open_default(|_| Ok(())).unwrap().join().unwrap();

    // Dropping the user session while its callback is in flight cannot release storage.
    let (entered, seen) = mpsc::sync_channel(1);
    let (finish, wait) = mpsc::sync_channel(1);
    let session = RETIRING
        .open_default(move |_| {
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(2)).unwrap();
            Ok(())
        })
        .unwrap();
    seen.recv_timeout(Duration::from_secs(2)).unwrap();
    drop(session);
    assert_eq!(
        RETIRING.open_default(|_| Ok(())).err(),
        Some(DeviceError::Busy)
    );
    finish.send(()).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        match RETIRING.open_default(|_| Ok(())) {
            Ok(mut session) => {
                session.join().unwrap();
                break;
            }
            Err(DeviceError::Busy) if std::time::Instant::now() < deadline => {
                std::thread::yield_now()
            }
            _ => panic!("device failed to retire"),
        }
    }
}
