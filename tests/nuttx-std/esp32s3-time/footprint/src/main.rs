//! Same minimal HAL consumer for step-only and software-adjustment builds.
#[cfg(not(target_os = "nuttx"))]
fn main() {
    std::process::exit(2);
}

#[cfg(target_os = "nuttx")]
fn main() {
    use std::hint::black_box;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    use time::Control;

    let start = Instant::now();
    let mut clock = time::open().unwrap();
    clock
        .set(black_box(UNIX_EPOCH + Duration::from_secs(1_800_000_000)))
        .unwrap();
    if black_box(clock.capabilities()).slew_rate_ppm.is_some() {
        clock.replace_adjustment(black_box(500)).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        black_box(clock.pending_adjustment().unwrap());
        clock.replace_adjustment(black_box(-500)).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        black_box(clock.cancel_adjustment().unwrap());
    } else {
        assert_eq!(clock.replace_adjustment(500), Err(time::Error::Unsupported));
        assert_eq!(clock.pending_adjustment(), Err(time::Error::Unsupported));
        assert_eq!(clock.cancel_adjustment(), Err(time::Error::Unsupported));
    }
    black_box((SystemTime::now(), start.elapsed()));
}
