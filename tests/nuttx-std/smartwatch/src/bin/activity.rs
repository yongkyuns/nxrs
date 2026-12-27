//! Exercise the same watch runtime and native BMI270 driver with scripted motion.
#[path = "../support.rs"]
mod support;
use support::*;

unsafe extern "C" {
    fn tracker_sim_imu_acceleration(x: i16, y: i16, z: i16);
    fn tracker_sim_imu_fault(failed: bool);
}

fn main() {
    // SAFETY: These fixture controls update the native I2C model under its lock.
    unsafe {
        tracker_sim_imu_fault(false);
        tracker_sim_imu_acceleration(0, 0, 8192); // 1 g with the 4 g range.
    }
    let watch = WatchFixture::start();
    // The first row of digit 0 lights columns 1–3; a valid settled reading
    // must appear before changing the acceleration.
    wait_pixels(&[pixel(20, 166, 0xe71c), pixel(23, 161, WHITE)]);
    unsafe { tracker_sim_imu_acceleration(0, 0, 10_000) };
    // Digit 1 has just the middle column lit on its first row.
    wait_pixels(&[pixel(20, 166, CARD), pixel(23, 161, WHITE)]);
    unsafe { tracker_sim_imu_fault(true) };
    // Both pixels return to card background when the optional IMU fails.
    wait_pixels(&[pixel(20, 166, CARD), pixel(23, 161, CARD)]);
    watch.tap(120);
    check_page(120, activity_content());
    wait_pixels(&[pixel(20, 166, CARD), pixel(23, 161, CARD)]);
    assert!(matches!(touch::open(|_| true), Err(touch::Error::Busy)));
    watch.finish();
    println!("SMARTWATCH ACTIVITY PASS native BMI270 steps, fault and touch retirement");
}
