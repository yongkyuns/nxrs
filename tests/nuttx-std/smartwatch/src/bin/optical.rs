//! Exercise the ordinary watch with the native optical and BMI270 models.
#[path = "../support.rs"]
mod support;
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
    let watch = WatchFixture::start();
    // The first rows of the 60 BPM value use the real font and panel pixels.
    wait_pixels_for(
        &[
            pixel(137, 166, 0xe71c),
            pixel(154, 166, 0xe71c),
        ],
        8000,
    );
    // Accelerate the actual IMU. Motion must clear the pulse display while
    // optical acquisition continues and the Step value advances.
    unsafe { tracker_sim_imu_acceleration(0, 0, 10_000) };
    wait_pixels(&[
        pixel(137, 166, CARD),
        pixel(154, 166, CARD),
        pixel(23, 161, WHITE),
        pixel(20, 166, CARD),
    ]);
    watch.tap(120);
    check_page(120, activity_content());
    watch.finish();
    assert!(unsafe { ppg_fixture_idle() });
    println!("SMARTWATCH OPTICAL PASS native pulse, motion invalidation and joined retirement");
}
