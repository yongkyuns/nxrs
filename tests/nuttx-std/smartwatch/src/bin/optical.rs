//! Exercise the ordinary watch with the native optical and BMI270 models.
#[path = "../optical_input.rs"]
mod optical_input;
#[path = "../support.rs"]
mod support;
use std::sync::atomic::Ordering;
use support::*;

unsafe extern "C" {
    fn tracker_sim_imu_acceleration(x: i16, y: i16, z: i16);
    fn tracker_sim_imu_fault(failed: bool);
    fn ppg_fixture_idle() -> bool;
}

fn main() {
    unsafe {
        tracker_sim_imu_fault(false);
        tracker_sim_imu_acceleration(0, 0, 8192);
    }
    let (stop, injector) = optical_input::start();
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
