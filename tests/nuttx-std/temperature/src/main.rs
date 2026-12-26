//! Run the actual temperature HAL through the native register model.
#[cfg(target_os = "nuttx")]
fn main() {
    use std::{
        thread,
        time::{Duration, Instant},
    };
    use temperature::{Device, DeviceError, Progress, Retirement, Session};

    unsafe extern "C" {
        fn temperature_fixture_reset(raw: i16, ready: bool);
        fn temperature_fixture_transfers() -> u32;
        fn temperature_fixture_times(times: &mut [u64; 2]);
        fn temperature_fixture_idle() -> bool;
    }

    let selected = device::temperature();
    let mut last = 0;
    for raw in [7250, -100] {
        unsafe { temperature_fixture_reset(raw, true) };
        let mut session = selected.open().unwrap();
        assert_eq!(selected.open().err(), Some(DeviceError::Busy));
        let Progress::Pending(deadline) = session.sample().unwrap() else {
            panic!("early sample")
        };
        let transactions = unsafe { temperature_fixture_transfers() };
        assert_eq!(session.sample(), Ok(Progress::Pending(deadline)));
        assert_eq!(unsafe { temperature_fixture_transfers() }, transactions);
        thread::sleep(
            deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(1),
        );
        let Progress::Sample(sample) = session.sample().unwrap() else {
            panic!("missing sample")
        };
        assert!((sample.temperature_c - f32::from(raw) * 0.005).abs() < f32::EPSILON);
        assert!(sample.timestamp_us > last);
        last = sample.timestamp_us;
        let mut times = [0; 2];
        unsafe { temperature_fixture_times(&mut times) };
        let uncertainty = u64::from(sample.timestamp_uncertainty_us);
        assert!(sample.timestamp_us.saturating_sub(uncertainty) <= times[0]);
        assert!(sample.timestamp_us + uncertainty >= times[1]);
        let (capture, bound) = sample.local_instant().unwrap();
        assert!(capture <= Instant::now() && bound >= Duration::from_micros(uncertainty));
        assert_eq!(session.close(), Ok(Retirement::Closed));
        assert!(unsafe { temperature_fixture_idle() });
        println!(
            "Temperature: {:+.2} C, time {} ± {} us",
            sample.temperature_c, sample.timestamp_us, uncertainty
        );
    }

    unsafe { temperature_fixture_reset(7250, false) };
    let mut session = selected.open().unwrap();
    let Progress::Pending(deadline) = session.sample().unwrap() else {
        panic!("early sample")
    };
    thread::sleep(deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(1));
    assert_eq!(session.sample(), Err(DeviceError::Timeout));
    assert_eq!(session.sample(), Err(DeviceError::Timeout));
    assert_eq!(session.close(), Ok(Retirement::Closed));
    assert!(unsafe { temperature_fixture_idle() });

    unsafe { temperature_fixture_reset(7250, true) };
    let mut session = selected.open().unwrap();
    let Progress::Pending(deadline) = session.sample().unwrap() else {
        panic!("early sample")
    };
    assert_eq!(session.close(), Ok(Retirement::Pending(deadline)));
    thread::sleep(deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(1));
    assert_eq!(session.close(), Ok(Retirement::Closed));
    assert!(unsafe { temperature_fixture_idle() });
    assert!(selected.open().is_ok());
    println!("TEMPERATURE PASS one conversion, timeout, retirement and reopen");
}

#[cfg(not(target_os = "nuttx"))]
fn main() {
    eprintln!("Select the native temperature qualification profile");
}
