//! Native device qualification. The test controller drives the sensor model.
#[cfg(target_os = "nuttx")]
mod native {
    use messaging::{DeliveryError, Rejected};
    use ppg::{Device, Event, Session, TimestampSource};
    use std::{
        sync::mpsc::TrySendError,
        thread,
        time::{Duration, Instant},
    };

    unsafe extern "C" {
        fn ppg_fixture_push(sample: u32, observed_us: &mut u64) -> i32;
        fn ppg_fixture_overflow() -> i32;
        fn ppg_fixture_idle() -> bool;
        fn ppg_fixture_worker_stack(usage: &mut [usize; 2]);
    }

    fn delivery() -> (
        impl FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static,
        messaging::Inbox<Event>,
    ) {
        let (tx, rx) = messaging::bounded(16);
        (
            move |event| {
                tx.try_send(event).map_err(|error| {
                    let (value, error) = match error {
                        TrySendError::Full(value) => (value, DeliveryError::Full),
                        TrySendError::Disconnected(value) => (value, DeliveryError::Closed),
                    };
                    Rejected { value, error }
                })
            },
            rx,
        )
    }

    pub fn run() {
        let device = device::ppg();
        let periodic = std::env::args().any(|arg| arg == "--periodic");
        let timing = if periodic {
            TimestampSource::Periodic
        } else {
            TimestampSource::Watermark
        };
        let mut previous_time = None;
        for cycle in 0..2 {
            let (sink, inbox) = delivery();
            let (mut session, config) = device.open(sink).unwrap();
            assert_eq!(config.sample_interval_us, 19_989);
            assert_eq!(device.open(|_| Ok(())).err(), Some(ppg::DeviceError::Busy));
            let mut injected = Vec::new();
            let mut samples = Vec::new();
            for i in 0..40u32 {
                thread::sleep(Duration::from_millis(20));
                let mut observed = 0;
                assert_eq!(unsafe { ppg_fixture_push(0x20000 + i, &mut observed) }, 0);
                injected.push(observed);
                while let Ok(event) = inbox.try_recv() {
                    let Event::Sample(sample) = event else {
                        panic!("unexpected fault: {event:?}")
                    };
                    samples.push(sample);
                }
            }
            let until = Instant::now() + Duration::from_millis(150);
            while samples.len() < 36 {
                let event = inbox
                    .wait(Some(until.saturating_duration_since(Instant::now())))
                    .unwrap();
                let Event::Sample(sample) = event else {
                    panic!("unexpected fault: {event:?}")
                };
                samples.push(sample);
            }
            for (i, sample) in samples.iter().enumerate() {
                assert_eq!(sample.sequence, i as u64);
                assert_eq!(sample.timestamp_source, timing);
                assert_eq!(sample.sample_interval_us, 19_989);
                let expected = (f64::from(0x20000u32 + i as u32) / 524_287.0) as f32;
                assert!((sample.relative_intensity - expected).abs() < 2.0 * f32::EPSILON);
                assert!(sample.timestamp_uncertainty_us > 0);
                assert!(
                    sample.timestamp_us.abs_diff(injected[i])
                        <= u64::from(sample.timestamp_uncertainty_us) + 5_000
                );
                assert!(previous_time.is_none_or(|last| sample.timestamp_us > last));
                previous_time = Some(sample.timestamp_us);
            }
            let mut stack = [0; 2];
            unsafe { ppg_fixture_worker_stack(&mut stack) };
            assert!(stack[1] > 0 && stack[1] < stack[0], "stack: {stack:?}");
            session.request_stop().unwrap();
            session.join().unwrap();
            assert!(session.is_finished());
            assert!(unsafe { ppg_fixture_idle() });
            println!(
                "PPG cycle {}: {} ordered samples, stack {}/{} B, joined",
                cycle + 1,
                samples.len(),
                stack[1],
                stack[0]
            );
        }

        let (sink, inbox) = delivery();
        let (mut session, _) = device.open(sink).unwrap();
        assert_eq!(unsafe { ppg_fixture_overflow() }, 0);
        let Event::Failed(fault) = inbox.wait(Some(Duration::from_secs(1))).unwrap() else {
            panic!("overflow delivered a sample")
        };
        assert_eq!(fault.next_sequence, Some(0));
        assert_eq!(fault.capture, Some(ppg::DeviceError::Gap));
        assert_eq!(fault.retirement, None);
        assert_eq!(session.join(), Err(ppg::JoinError::Fault(fault)));
        assert!(unsafe { ppg_fixture_idle() });

        let (mut session, _) = device.open(|_| Ok(())).unwrap();
        session.request_stop().unwrap();
        session.join().unwrap();
        assert!(unsafe { ppg_fixture_idle() });
        println!("PPG: ordered clock, overflow and cancellation verified");
    }
}

fn main() {
    #[cfg(target_os = "nuttx")]
    native::run();
    #[cfg(not(target_os = "nuttx"))]
    eprintln!("Select the native PPG qualification profile");
}
