//! Shared fixture-only pacing of the native optical register model.
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn ppg_fixture_push(sample: u32, observed_us: &mut u64) -> i32;
}

pub fn start() -> (Arc<AtomicBool>, thread::JoinHandle<()>) {
    let stop = Arc::new(AtomicBool::new(false));
    let cancel = stop.clone();
    let injector = thread::Builder::new()
        .stack_size(4096)
        .spawn(move || {
            let interval = Duration::from_millis(20);
            let mut next = Instant::now() + interval;
            let mut count = 0;
            while !cancel.load(Ordering::Acquire) {
                thread::sleep(next.saturating_duration_since(Instant::now()));
                let phase = (count % 50) as f32 * std::f32::consts::TAU / 50.0;
                let sample = (0x30000 as f32 + 0x10000 as f32 * phase.sin()) as u32;
                let mut captured_us = 0;
                if unsafe { ppg_fixture_push(sample, &mut captured_us) } == 0 {
                    count += 1;
                }
                // Pace model conversions on an absolute clock; never catch up
                // with a burst if the test controller itself was preempted.
                next = (next + interval).max(Instant::now() + Duration::from_millis(1));
            }
        })
        .unwrap();
    (stop, injector)
}
