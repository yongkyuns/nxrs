//! Exercise the ordinary watch with the native optical and BMI270 models.
#[path = "../support.rs"]
mod support;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use support::*;

unsafe extern "C" {
    fn tracker_sim_imu_acceleration(x: i16, y: i16, z: i16);
    fn tracker_sim_imu_fault(failed: bool);
    fn ppg_fixture_push(sample: u32, observed_us: &mut u64) -> i32;
    fn ppg_fixture_idle() -> bool;
}

fn main() {
    unsafe {
        tracker_sim_imu_fault(false);
        tracker_sim_imu_acceleration(0, 0, 8192);
    }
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
    let watch = WatchFixture::start();
    // The first rows of the 60 BPM value use the real font and panel pixels.
    wait_pixels_for(
        &[
            pixel(139, 165, WHITE),
            pixel(137, 165, CARD),
            pixel(137, 167, WHITE),
            pixel(149, 165, WHITE),
            pixel(147, 167, WHITE),
        ],
        8000,
    );
    // Accelerate the actual IMU. Motion must clear the pulse display while
    // optical acquisition continues and the Step value advances.
    unsafe { tracker_sim_imu_acceleration(0, 0, 10_000) };
    wait_pixels(&[
        pixel(139, 165, CARD),
        pixel(137, 167, CARD),
        pixel(149, 165, CARD),
        pixel(23, 165, WHITE),
        pixel(21, 165, CARD),
    ]);
    watch.tap(120);
    check_page(120, activity_content());
    stop.store(true, Ordering::Release);
    injector.join().unwrap();
    watch.finish();
    assert!(unsafe { ppg_fixture_idle() });
    println!("SMARTWATCH OPTICAL PASS native pulse, motion invalidation and joined retirement");
}
