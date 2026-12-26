//! Native watch history, temperature, local alarm and reopen qualification.
#[path = "../optical_input.rs"]
mod optical_input;
#[path = "../support.rs"]
mod support;
use std::{
    fs,
    sync::atomic::Ordering,
    thread,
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
        let (stop, injector) = optical_input::start();
        let watch = WatchFixture::start();
        watch.tap(120);
        check_page(120, activity_content());
        wait_pixels(&[
            pixel(84, 80, MUTED),
            pixel(85, 80, BACKGROUND),
            pixel(88, 80, MUTED),
        ]);
        let start = Instant::now();
        watch.tap_at(120, 91);
        wait_pixels(&[
            pixel(28, 94, BACKGROUND),
            pixel(29, 94, WHITE),  // step 0
            pixel(134, 94, WHITE), // pulse 60
            pixel(29, 105, BACKGROUND),
            pixel(30, 105, WHITE), // step 1
            pixel(132, 105, BACKGROUND),
            pixel(132, 108, WHITE), // pulse --
        ]);
        let enter_us = start.elapsed().as_micros();
        let start = Instant::now();
        watch.tap_at(120, 121);
        check_page(120, activity_content());
        println!(
            "watch history touch-to-pixel: enter_us={enter_us} return_us={}",
            start.elapsed().as_micros()
        );
        stop.store(true, Ordering::Release);
        injector.join().unwrap();
        watch.finish();
        assert!(unsafe { ppg_fixture_idle() && temperature_fixture_idle() });
        println!("SMARTWATCH HISTORY FULL PASS");
        return;
    }
    assert!(matches!(mode.as_str(), "first" | "second"));
    let (stop, injector) = optical_input::start();
    let watch = WatchFixture::start();
    wait_pixels(&[pixel(21, 165, WHITE), pixel(23, 165, WHITE)]);
    watch.tap(120);
    check_page(120, activity_content());
    wait_pixels(&[
        pixel(81, 80, MUTED),
        pixel(82, 80, BACKGROUND),
        pixel(85, 80, MUTED),
    ]);
    let summary_deadline = Instant::now() + Duration::from_secs(61);
    // Real temperature model and stationary 60 BPM pulse display.
    wait_pixels(&[
        pixel(117, 71, WHITE),
        pixel(121, 71, BACKGROUND),
        pixel(125, 71, WHITE),
        pixel(135, 71, WHITE),
    ]);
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
    if mode == "second" {
        unsafe { tracker_sim_imu_acceleration(0, 0, 10_000) };
        wait_pixels(&[
            pixel(21, 165, CARD),
            pixel(23, 165, WHITE),
            pixel(139, 165, CARD),
            pixel(149, 165, CARD),
        ]);
    }
    watch.tap(170);
    wait_pixels(&[pixel(19, 159, CARD), pixel(21, 159, WHITE)]);
    watch.tap_at(120, 165);
    wait_pixels(&[pixel(64, 182, MUTED), pixel(65, 182, CARD)]);
    wait_pixels_for(&[pixel(19, 159, ACCENT), pixel(21, 159, ACCENT)], 65_000);
    // A rounded whole-second alarm can fire before the monotonic summary.
    // The fixture waits through the actual scheduled minute independently.
    thread::sleep(summary_deadline.saturating_duration_since(Instant::now()));
    watch.tap_at(120, 165);
    wait_pixels(&[pixel(19, 159, CARD), pixel(21, 159, WHITE)]);
    report_history_stack();
    stop.store(true, Ordering::Release);
    injector.join().unwrap();
    watch.finish();
    assert!(unsafe { ppg_fixture_idle() && temperature_fixture_idle() });
    println!("SMARTWATCH SUMMARY PASS {mode}");
}
