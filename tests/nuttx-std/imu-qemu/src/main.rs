//! Exercise the production NuttX IMU provider through the test-owned devices.
use imu::{AppliedConfig, Config, Device as _, DeviceError, Event, ImuSample, Session};
use messaging::{bounded, DeliveryError, Inbox, Rejected};
use std::{
    sync::mpsc::TrySendError,
    thread,
    time::{Duration, Instant},
};

#[cfg(feature = "recorded-playback")]
mod playback;

unsafe extern "C" {
    fn imu_fixture_install() -> i32;
    fn imu_fixture_ready() -> bool;
    fn imu_fixture_push(overflow: bool) -> i32;
    fn imu_fixture_force_irq(high: bool) -> i32;
    fn imu_fixture_idle() -> bool;
}

const DEADLINE: Duration = Duration::from_secs(3);
const FRAMES: u64 = 6;
const CONFIG: Config = Config {
    min_rate_millihz: 100_000,
    max_rate_millihz: 110_000,
    accel_range_g: 4,
    gyro_range_dps: 2000,
    max_delivery_interval_us: 10_000,
};

fn open(expected: AppliedConfig) -> (impl Session, Inbox<Event>) {
    let (sender, inbox) = bounded(FRAMES as usize);
    let started = Instant::now();
    let (session, applied) = device::imu()
        .open(CONFIG, move |event| {
            sender.try_send(event).map_err(|error| match error {
                TrySendError::Full(value) => Rejected {
                    value,
                    error: DeliveryError::Full,
                },
                TrySendError::Disconnected(value) => Rejected {
                    value,
                    error: DeliveryError::Closed,
                },
            })
        })
        .expect("open NuttX IMU");
    let elapsed = started.elapsed();
    println!("IMU_OPEN_MS {}", elapsed.as_millis());
    // The mock has no electrical transfer delay. A tick-rounded sleep after
    // each configuration write previously stretched this into several seconds.
    assert!(
        elapsed < Duration::from_secs(1),
        "IMU initialization too slow: {elapsed:?}"
    );
    assert_eq!(applied, expected);
    (session, inbox)
}

fn wait_fixture_ready() {
    let end = Instant::now() + DEADLINE;
    // SAFETY: The fixture synchronizes its GPIO and bus state with the worker.
    while !unsafe { imu_fixture_ready() } {
        assert!(Instant::now() < end, "fixture did not become ready");
        thread::sleep(Duration::from_millis(1));
    }
}

fn publish(overflow: bool) {
    wait_fixture_ready();
    // SAFETY: Only the test thread publishes. The fixture owns the devices.
    assert_eq!(unsafe { imu_fixture_push(overflow) }, 0);
}

fn check_sample(sample: ImuSample, index: u64, sequence: u64, applied: AppliedConfig) {
    let index_f = index as f32;
    let expected_accel = [
        -4096.0 - 256.0 * index_f,
        2048.0 + 256.0 * index_f,
        8192.0 - 512.0 * index_f,
    ];
    let expected_gyro = [
        1024.0 + 128.0 * index_f,
        -2048.0 - 128.0 * index_f,
        512.0 + 64.0 * index_f,
    ];
    assert_eq!(sample.sequence, sequence);
    assert_eq!(sample.sample_interval_us, applied.delivery_interval_us);
    // Independent fixture expectations for the two chips' native sensitivities.
    let (accel_scale, gyro_scale, capture_time) = match applied.rate_millihz {
        100_000 => (
            4.0 * 9.80665 / 32768.0,
            2000.0_f32.to_radians() / 32768.0,
            true,
        ),
        104_000 => (0.122 * 9.80665 / 1000.0, 0.070_f32.to_radians(), false),
        rate => panic!("unexpected applied rate {rate}"),
    };
    assert_eq!(sample.is_capture_time, capture_time);
    for (value, raw) in sample.accel_mps2.into_iter().zip(expected_accel) {
        assert!((value - raw * accel_scale).abs() < 1e-4);
    }
    for (value, raw) in sample.gyro_rps.into_iter().zip(expected_gyro) {
        assert!((value - raw * gyro_scale).abs() < 1e-4);
    }
}

fn finish(session: &mut impl Session, expected: Result<(), DeviceError>) {
    assert_eq!(session.join(), expected);
    assert_eq!(session.dropped(), 0);
    // SAFETY: The joined worker can no longer access the fixture.
    assert!(unsafe { imu_fixture_idle() });
}

fn receive_burst(inbox: &Inbox<Event>, applied: AppliedConfig, offset: u64) {
    publish(false);
    let mut previous = None;
    for index in 0..FRAMES {
        let Event::Sample(sample) = inbox.wait(Some(DEADLINE)).expect("FIFO sample") else {
            panic!("unexpected IMU fault");
        };
        check_sample(sample, index, offset + index + 1, applied);
        if let Some(timestamp) = previous.replace(sample.timestamp_us) {
            if sample.is_capture_time {
                assert_eq!(
                    sample.timestamp_us - timestamp,
                    u64::from(sample.sample_interval_us)
                );
            } else {
                assert!(sample.timestamp_us >= timestamp);
            }
        }
    }
}

fn sample_burst(applied: AppliedConfig, expect_silence: bool) {
    let (mut session, inbox) = open(applied);
    receive_burst(&inbox, applied, 0);
    if expect_silence {
        // After actual samples, the steady-state deadline is much shorter
        // than the first-use allowance.
        let start = Instant::now();
        let event = inbox.wait(Some(Duration::from_secs(1))).expect("steady-state source fault");
        let Event::Failed(fault @ (DeviceError::InterruptTimeout | DeviceError::SampleTimeout)) = event else {
            panic!("unexpected steady-state fault: {event:?}");
        };
        assert!(start.elapsed() < Duration::from_secs(1));
        finish(&mut session, Err(fault));
        println!("IMU_STEADY_PROGRESS_FAULT {fault:?}");
    } else {
        session.request_stop().expect("request IMU stop");
        finish(&mut session, Ok(()));
    }
    assert!(
        inbox.try_recv().is_err(),
        "unexpected event after the FIFO burst"
    );
}

fn jitter_bursts(applied: AppliedConfig) {
    let (mut session, inbox) = open(applied);
    receive_burst(&inbox, applied, 0);
    // A rising edge may precede usable FIFO contents, or remain high briefly.
    // The periodic fixture experiences the same empty-FIFO interval.
    wait_fixture_ready();
    assert_eq!(unsafe { imu_fixture_force_irq(true) }, 0);
    thread::sleep(Duration::from_millis(70));
    assert_eq!(unsafe { imu_fixture_force_irq(false) }, 0);
    thread::sleep(Duration::from_millis(50));
    receive_burst(&inbox, applied, FRAMES);
    thread::sleep(Duration::from_millis(180));
    receive_burst(&inbox, applied, 2 * FRAMES);

    // A permanently asserted empty IRQ must still terminate at the existing
    // progress deadline. It may not spin or fail at the first empty drain.
    wait_fixture_ready();
    let started = Instant::now();
    assert_eq!(unsafe { imu_fixture_force_irq(true) }, 0);
    assert_eq!(
        inbox.wait(Some(Duration::from_secs(1))),
        Ok(Event::Failed(DeviceError::SampleTimeout))
    );
    assert!(started.elapsed() >= Duration::from_millis(180));
    finish(&mut session, Err(DeviceError::SampleTimeout));
    let (mut reopened, inbox) = open(applied);
    receive_burst(&inbox, applied, 0);
    reopened.request_stop().unwrap();
    finish(&mut reopened, Ok(()));
    println!("IMU_JITTER PASS samples=24 fault=SampleTimeout");
}

fn main() {
    // SAFETY: The fixture registers test-owned device nodes before opening the HAL.
    assert_eq!(unsafe { imu_fixture_install() }, 0);
    let applied = device::imu()
        .resolve(CONFIG)
        .expect("resolve IMU");
    println!("IMU_RATE rate_millihz={}", applied.rate_millihz);

    #[cfg(feature = "recorded-playback")]
    if std::env::args().nth(1).as_deref() == Some("playback") {
        playback::run(applied);
        return;
    }

    sample_burst(applied, true);
    let (mut session, inbox) = open(applied);
    publish(true);
    assert_eq!(
        inbox.wait(Some(DEADLINE)),
        Ok(Event::Failed(DeviceError::Full))
    );
    finish(&mut session, Err(DeviceError::Full));
    assert_eq!(session.join(), Err(DeviceError::Full));
    let (mut silent, inbox) = open(applied);
    // Leave the fixture's bus and FIFO empty with no interrupt after setup.
    let event = inbox.wait(Some(DEADLINE)).expect("source progress fault");
    let fault = match event {
        Event::Failed(error @ (DeviceError::InterruptTimeout | DeviceError::SampleTimeout)) => error,
        other => panic!("expected source progress fault, got {other:?}"),
    };
    finish(&mut silent, Err(fault));
    println!("IMU_PROGRESS_FAULT {fault:?}");
    // Prove the lease is available for another complete acquisition.
    sample_burst(applied, false);

    jitter_bursts(applied);
    println!("IMU_QEMU PASS samples=12 overflow=1 reopens=3");
}
