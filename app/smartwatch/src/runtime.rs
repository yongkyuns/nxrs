//! Portable composition and joined retirement of the watch capabilities.
use crate::{Failure, Snapshot, Watch};
use battery::Device as _;
use display::Device as _;
use std::sync::mpsc::TrySendError;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use touch::{Device as _, Session as _};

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
            .and_then(|status| match status.battery {
                battery::BatteryPresence::Present(battery) => battery.percent,
                _ => None,
            }),
        ..Snapshot::default()
    };
    (reading, next)
}

/// Run the watch with the selected display, touch and optional battery.
pub fn run() -> Result<(), Failure> {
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

    let result = watch.run(&inbox, report);
    if let Err(error) = touch.request_stop() {
        eprintln!("smartwatch touch stop: {error:?}");
    }
    if let Err(error) = touch.join() {
        if matches!(&result, Err(Failure::TouchClosed)) {
            return Err(Failure::Touch(error));
        }
        eprintln!("smartwatch touch join: {error:?}");
    }
    result
}
