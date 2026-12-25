//! Compose the watch with profile-selected capabilities.
#![forbid(unsafe_code)]

use battery::Device as _;
use display::Device as _;
use nxrs_smartwatch::{Snapshot, Watch};
use std::process::ExitCode;
use std::sync::mpsc::{RecvTimeoutError, TrySendError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use touch::{Device as _, Session as _};

#[derive(Debug)]
enum Failure {
    Display(display::Error),
    Touch(touch::Error),
    TouchClosed,
}

fn report() -> (Snapshot, Instant) {
    let wall = SystemTime::now().duration_since(UNIX_EPOCH).ok();
    let next = Instant::now()
        + wall.map_or(Duration::from_secs(60), |time| {
            Duration::from_secs(60 - time.as_secs() % 60)
                .saturating_sub(Duration::from_nanos(u64::from(time.subsec_nanos())))
        });
    let reading = Snapshot {
        utc_minute: wall.map(|time| time.as_secs() / 60),
        battery_percent: device::battery::primary_battery()
            .status()
            .ok()
            .and_then(|status| status.battery)
            .and_then(|battery| battery.percent),
        ..Snapshot::default()
    };
    (reading, next)
}

fn run() -> Result<(), Failure> {
    let display = device::display::primary_display()
        .open()
        .map_err(Failure::Display)?;
    let mut watch = Watch::new(display).map_err(Failure::Display)?;
    let (events, inbox) = messaging::bounded(16);
    let mut missed = false;
    let mut touch = device::touch::primary_touch()
        .open(move |event| {
            match events.try_send((event, missed)) {
                Ok(()) => missed = false,
                Err(TrySendError::Full(_)) => missed = true,
                Err(TrySendError::Disconnected(_)) => return false,
            }
            true
        })
        .map_err(Failure::Touch)?;

    let result = (|| {
        let (mut reading, mut next) = report();
        let mut retry_at = Instant::now();
        let mut failures = 0;
        loop {
            let now = Instant::now();
            if now >= retry_at {
                match watch.present(reading) {
                    Ok(()) => failures = 0,
                    Err(error) => {
                        failures += 1;
                        if failures == 3 {
                            return Err(Failure::Display(error));
                        }
                        retry_at = Instant::now() + Duration::from_secs(1);
                    }
                }
            }
            let deadline = if failures == 0 {
                next
            } else {
                next.min(retry_at)
            };
            match inbox.wait(Some(deadline.saturating_duration_since(Instant::now()))) {
                Ok((event, missed)) => watch.input(event, missed),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(Failure::TouchClosed),
            }
            if Instant::now() >= next {
                // Clock/battery refresh and display retry use the same wait
                // point as touch. Touch activity cannot delay a deadline.
                (reading, next) = report();
            }
        }
    })();
    if let Err(error) = touch.request_stop() {
        eprintln!("smartwatch touch stop: {error:?}");
    }
    if let Err(error) = touch.join() {
        eprintln!("smartwatch touch join: {error:?}");
    }
    result
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            match error {
                Failure::Display(cause) => eprintln!("smartwatch display: {cause:?}"),
                Failure::Touch(cause) => eprintln!("smartwatch touch: {cause:?}"),
                Failure::TouchClosed => eprintln!("smartwatch touch closed"),
            }
            ExitCode::FAILURE
        }
    }
}
