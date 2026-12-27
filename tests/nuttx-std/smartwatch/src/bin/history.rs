//! Native watch history, temperature, local alarm and reopen qualification.
#[path = "../support.rs"]
mod support;
use std::{
    fs, thread,
    time::{Duration, Instant},
};
use support::*;

unsafe extern "C" {
    fn tracker_sim_imu_acceleration(x: i16, y: i16, z: i16);
    fn tracker_sim_imu_fault(failed: bool);
    fn temperature_fixture_reset(raw: i16, ready: bool);
    fn temperature_fixture_idle() -> bool;
    fn ppg_fixture_idle() -> bool;
}

fn report_history_stack() {
    for entry in fs::read_dir("/proc").unwrap().flatten() {
        let path = entry.path();
        if !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.parse::<u32>().is_ok())
        {
            continue;
        }
        let Ok(status) = fs::read_to_string(path.join("status")) else {
            continue;
        };
        if !status.lines().any(|line| {
            line.strip_prefix("Name:")
                .is_some_and(|name| name.trim() == "watch-history")
        }) {
            continue;
        }
        let stack = fs::read_to_string(path.join("stack")).unwrap();
        let field = |key| {
            stack
                .lines()
                .find_map(|line| line.strip_prefix(key))
                .unwrap()
                .trim()
                .parse::<usize>()
                .unwrap()
        };
        let (size, used) = (field("StackSize:"), field("StackUsed:"));
        assert!(used > 0 && used < size);
        println!("watch-history stack: used={used} reserved={size}");
        return;
    }
    panic!("missing storage worker");
}

fn main() {
    let mode = std::env::args().nth(1).expect("first, second or full");
    unsafe {
        tracker_sim_imu_fault(false);
        tracker_sim_imu_acceleration(0, 0, 8192);
        temperature_fixture_reset(7250, true); // 36.25°C
    }
    if mode == "full" {
        let watch = WatchFixture::start();
        watch.tap(120);
        check_page(120, activity_content());
        wait_pixels(&[
            pixel(84, 85, MUTED),
            pixel(131, 87, BACKGROUND),
            pixel(102, 83, 0x94b2),
        ]);
        let start = Instant::now();
        watch.tap_at(120, 91);
        wait_pixels(&[
            pixel(29, 98, 0xef7d), // step 0
            pixel(31, 100, BACKGROUND),
            pixel(133, 98, 0xef7d), // pulse 60
            pixel(142, 96, 0xef7d),
            pixel(31, 108, 0xef7d), // step 1
            pixel(29, 111, BACKGROUND),
            pixel(133, 109, BACKGROUND),
            pixel(135, 111, WHITE), // pulse --
        ]);
        let enter_us = start.elapsed().as_micros();
        let start = Instant::now();
        watch.tap_at(120, 121);
        check_page(120, activity_content());
        println!(
            "watch history touch-to-pixel: enter_us={enter_us} return_us={}",
            start.elapsed().as_micros()
        );
        watch.finish();
        assert!(unsafe { ppg_fixture_idle() && temperature_fixture_idle() });
        println!("SMARTWATCH HISTORY FULL PASS");
        return;
    }
    assert!(matches!(mode.as_str(), "first" | "second"));
    let watch = WatchFixture::start();
    wait_pixels(&[pixel(20, 166, 0xe71c), pixel(23, 161, WHITE)]);
    watch.tap(120);
    check_page(120, activity_content());
    wait_pixels(&[
        pixel(131, 87, 0x94b2),
        pixel(84, 85, BACKGROUND),
        pixel(135, 89, MUTED),
    ]);
    let summary_deadline = Instant::now() + Duration::from_secs(61);
    // Real temperature model and stationary 60 BPM pulse display.
    wait_pixels(&[
        pixel(121, 77, WHITE),
        pixel(126, 73, WHITE),
        pixel(137, 73, WHITE),
        pixel(139, 77, 0x2945),
    ]);
    wait_pixels_for(
        &[
            pixel(137, 166, 0xe71c),
            pixel(154, 166, 0xe71c),
        ],
        8000,
    );
    if mode == "second" {
        unsafe { tracker_sim_imu_acceleration(0, 0, 10_000) };
        wait_pixels(&[
            pixel(20, 166, CARD),
            pixel(23, 161, WHITE),
            pixel(137, 166, CARD),
            pixel(154, 166, CARD),
        ]);
    }
    watch.tap(170);
    wait_pixels(&[pixel(29, 164, 0xef9d), pixel(44, 159, WHITE)]);
    watch.tap_at(120, 165);
    wait_pixels(&[pixel(73, 183, 0x8c71), pixel(78, 182, CARD)]);
    wait_pixels_for(&[pixel(29, 164, 0x4ef9), pixel(44, 159, ACCENT)], 65_000);
    // A rounded whole-second alarm can fire before the monotonic summary.
    // The fixture waits through the actual scheduled minute independently.
    thread::sleep(summary_deadline.saturating_duration_since(Instant::now()));
    watch.tap_at(120, 165);
    wait_pixels(&[pixel(29, 164, 0xef9d), pixel(44, 159, WHITE)]);
    report_history_stack();
    watch.finish();
    assert!(unsafe { ppg_fixture_idle() && temperature_fixture_idle() });
    println!("SMARTWATCH SUMMARY PASS {mode}");
}
