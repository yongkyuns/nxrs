use messaging::bounded;
use std::{process::ExitCode, sync::mpsc::TryRecvError, thread, time::Duration};

unsafe extern "C" {
    fn timer_test_pin_cpu(cpu: u32) -> i32;
    fn timer_test_notification_pairs(counts: *mut u32) -> i32;
}

const ROUNDS: u8 = 16;
const WAIT: Duration = Duration::from_secs(2);

fn main() -> ExitCode {
    // SAFETY: these qualification helpers bind only the calling task.
    assert_eq!(unsafe { timer_test_pin_cpu(0) }, 0);
    for round in 0..ROUNDS {
        let (sender, inbox) = bounded(4);
        let callback = move || {
            let cpu = unsafe { timer_test_pin_cpu(1) };
            let _ = sender.try_send((round, cpu, false));
            // Deliberately keep LPWORK busy across several timer expirations.
            // This is a qualification workload, not production callback policy.
            thread::sleep(Duration::from_millis(100));
            let _ = sender.try_send((round, cpu, true));
        };
        let interval = Duration::from_millis(10);
        let mut timer = if round % 2 == 0 {
            timer::periodic(interval, callback)
        } else {
            timer::after(interval, callback)
        }
        .unwrap();
        assert_eq!(inbox.wait(Some(WAIT)), Ok((round, 1, false)));
        thread::sleep(Duration::from_millis(30));
        assert_eq!(inbox.try_recv(), Err(TryRecvError::Empty));
        // The timer is still executing on core 1 when cancellation starts
        // on core 0; cancellation must join it and discard queued expirations.
        timer.cancel().unwrap();
        assert_eq!(inbox.try_recv(), Ok((round, 1, true)));
        assert_eq!(inbox.try_recv(), Err(TryRecvError::Disconnected));
    }

    let mut counts = [0u32; 3];
    // SAFETY: counts is writable and the fixture retires all notifications
    // before returning.
    let status = unsafe { timer_test_notification_pairs(counts.as_mut_ptr()) };
    let [callbacks, mismatches, wrong_cpu] = counts;
    // One running and one pending work item are the maximum after publishing
    // stops. More than two callbacks proves execution overlapped publishing.
    let passed = status == 0 && callbacks > 2 && mismatches == 0 && wrong_cpu == 0;
    let result = if passed { "PASS" } else { "FAIL" };
    println!("TIMER_SMP {result} rounds={ROUNDS} owner=0 callback=1 notifications=20000 callbacks={callbacks} mismatches={mismatches} wrong_cpu={wrong_cpu}");
    if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
