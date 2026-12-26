//! Small public-API consumer; no transcript formatting or independent timer loop.
use std::hint::black_box;
use std::time::{Duration, Instant, SystemTime};

fn main() {
    black_box((Instant::now(), SystemTime::now()));
    // Both variants retain the ordinary wait API used by the client below.
    std::thread::sleep(Duration::from_millis(1));
    #[cfg(feature = "controller")]
    if !run() {
        std::process::exit(1);
    }
}

#[cfg(feature = "controller")]
fn run() -> bool {
    use time_sync::{Controller, InitialTime, Observation, Policy, Source, State};

    let Ok(clock) = os::clock::open() else {
        return false;
    };
    let policy = Policy {
        accuracy: Duration::from_millis(1),
        refresh_interval: Duration::from_secs(30),
        max_holdover: Duration::from_secs(60),
        max_slew_time: Duration::from_secs(10),
        clock_resolution: Duration::from_micros(100),
        drift_ppm: 10,
    };
    let Ok(mut controller) = Controller::new(
        clock,
        policy,
        [Source { priority: 1 }],
        InitialTime::Unknown,
    ) else {
        return false;
    };
    let sample = |epoch, offset: Duration| {
        black_box(Observation {
            source: 0,
            epoch,
            at: Instant::now(),
            utc: SystemTime::now() + offset,
            uncertainty: Duration::from_micros(200),
        })
    };
    if controller
        .observe(sample(
            controller.epoch(),
            Duration::from_secs(1_800_000_000),
        ))
        .is_err()
        || controller.poll().is_err()
        || controller
            .observe(sample(controller.epoch(), Duration::from_millis(2)))
            .is_err()
    {
        return false;
    }
    std::thread::sleep(Duration::from_millis(4_500));
    let Ok(status) = controller.poll() else {
        return false;
    };
    if black_box(status).state != State::Synchronized {
        return false;
    }
    if controller.suspend().is_err() || controller.resume().is_err() {
        return false;
    }
    if controller
        .observe(sample(controller.epoch(), Duration::ZERO))
        .is_err()
    {
        return false;
    }
    let Ok(status) = controller.poll() else {
        return false;
    };
    black_box(status).state == State::Synchronized
}
