//! Native watch history, temperature, local alarm and reopen qualification.
#[path = "../support.rs"]
mod support;
use std::fs;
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
    unsafe {
        tracker_sim_imu_fault(false);
        temperature_fixture_reset(7250, true); // 36.25°C
    }
    for step in [false, true] {
        unsafe { tracker_sim_imu_acceleration(0, 0, 8192) };
        let watch = WatchFixture::start();
        wait_pixels(&[pixel(21, 165, WHITE), pixel(23, 165, WHITE)]);
        watch.tap(120);
        check_page(120, activity_content());
        // TEMP 36.3 C: independent glyph pixels for 3, 6 and the later 3.
        wait_pixels(&[
            pixel(117, 71, WHITE),
            pixel(121, 71, BACKGROUND),
            pixel(125, 71, WHITE),
            pixel(135, 71, WHITE),
        ]);
        // First glyph of the independently expected HISTORY READY label.
        wait_pixels(&[
            pixel(81, 80, MUTED),
            pixel(82, 80, BACKGROUND),
            pixel(85, 80, MUTED),
        ]);
        if step {
            unsafe { tracker_sim_imu_acceleration(0, 0, 10_000) };
            wait_pixels(&[pixel(21, 165, CARD), pixel(23, 165, WHITE)]);
        }
        watch.tap(170);
        // OFF: the first O has lit middle columns and a dark first column.
        wait_pixels(&[pixel(19, 159, CARD), pixel(21, 159, WHITE)]);
        watch.tap_at(120, 165);
        // The armed hint is TAP TO CANCEL instead of TAP TO SET +1 MIN.
        wait_pixels(&[pixel(64, 182, MUTED), pixel(65, 182, CARD)]);
        // A real minute elapses, including ordinary scheduled health commit.
        // DUE's first D has a lit left column, distinct accent color.
        wait_pixels_for(&[pixel(19, 159, ACCENT), pixel(21, 159, ACCENT)], 65_000);
        watch.tap_at(120, 165);
        wait_pixels(&[pixel(19, 159, CARD), pixel(21, 159, WHITE)]);
        report_history_stack();
        watch.finish();
        assert!(unsafe { ppg_fixture_idle() && temperature_fixture_idle() });
    }
    let watch = WatchFixture::start();
    watch.tap(120);
    // The durable partition has two records and reopens with preservation full.
    wait_pixels(&[
        pixel(84, 80, MUTED),
        pixel(85, 80, BACKGROUND),
        pixel(88, 80, MUTED),
    ]);
    watch.finish();
    println!("SMARTWATCH HISTORY PASS native alarm, temperature, two summaries and full reopen");
}
