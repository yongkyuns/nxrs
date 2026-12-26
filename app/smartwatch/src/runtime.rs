//! Portable composition and joined retirement of the watch capabilities.
use crate::{
    activity::{Activity, RETIRE_RETRY},
    optical, Failure, OwnerEvent, Snapshot, Watch,
};
use battery::Device as _;
use display::Device as _;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::TrySendError,
    Arc,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use touch::{Device as _, Session as _};

fn clock_report() -> (Snapshot, Instant) {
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

struct ClockCache {
    reading: Snapshot,
    next: Instant,
}

impl ClockCache {
    fn refresh(&mut self, now: Instant, read: impl FnOnce() -> (Snapshot, Instant)) {
        if now >= self.next {
            (self.reading, self.next) = read();
        }
    }
}

#[derive(Default)]
struct Signals {
    refresh_pending: AtomicBool,
    touch_closed: AtomicBool,
}

#[derive(Clone)]
struct Updates {
    sender: messaging::Sender<OwnerEvent>,
    signals: Arc<Signals>,
}

impl Updates {
    fn notify(&self) {
        if !self.signals.refresh_pending.swap(true, Ordering::AcqRel)
            && self.sender.try_send(OwnerEvent::Refresh).is_err()
        {
            // A full inbox already wakes the owner, which reads latest values
            // on every turn. Allow a later change to request another hint.
            self.signals.refresh_pending.store(false, Ordering::Release);
        }
    }
}

struct TouchInput {
    updates: Updates,
    missed: bool,
}

impl TouchInput {
    fn deliver(&mut self, event: touch::Event) -> bool {
        match self
            .updates
            .sender
            .try_send(OwnerEvent::Touch(event, self.missed))
        {
            Ok(()) => self.missed = false,
            Err(TrySendError::Full(_)) => self.missed = true,
            Err(TrySendError::Disconnected(_)) => return false,
        }
        true
    }
}

impl Drop for TouchInput {
    fn drop(&mut self) {
        // Health retains a separate sender. Input retirement cannot rely on
        // the whole inbox disconnecting, or on a terminal hint fitting.
        self.updates
            .signals
            .touch_closed
            .store(true, Ordering::Release);
        self.updates.notify();
    }
}

/// Run the watch with the selected display and optional sensor/input capabilities.
pub fn run() -> Result<(), Failure> {
    let display = device::display::primary_display()
        .open()
        .map_err(Failure::Display)?;
    let mut watch = Watch::new(display).map_err(Failure::Display)?;
    let (sender, inbox) = messaging::bounded(16);
    let updates = Updates {
        sender,
        signals: Arc::new(Signals::default()),
    };
    let mut touch_input = TouchInput {
        updates: updates.clone(),
        missed: false,
    };
    let mut touch =
        match device::touch::primary_touch().open(move |event| touch_input.deliver(event)) {
            Ok(session) => Some(session),
            Err(touch::Error::Unsupported) => None,
            Err(error) => return Err(Failure::Touch(error)),
        };
    let (motion, [motion_reader]) =
        messaging::latest::channel(health_service::MotionWindow::default());
    let optical_updates = updates.clone();
    let mut optical = optical::start(device::ppg(), motion_reader, move || {
        optical_updates.notify()
    });
    let health_updates = updates.clone();
    let mut activity = Activity::start(
        device::imu(),
        (!optical.is_quiescent()).then_some(motion),
        move || health_updates.notify(),
    );
    let mut clock = ClockCache {
        reading: Snapshot::default(),
        next: Instant::now(),
    };
    let result = watch.run(&inbox, || {
        updates
            .signals
            .refresh_pending
            .store(false, Ordering::Release);
        if touch.is_some() && updates.signals.touch_closed.load(Ordering::Acquire) {
            return Err(Failure::TouchClosed);
        }
        clock.refresh(Instant::now(), clock_report);
        let now = Instant::now();
        let (activity_view, activity_deadline) = activity.reading(now);
        let (pulse, pulse_deadline) = optical.reading(now);
        let mut reading = clock.reading;
        reading.steps = activity_view.steps(now);
        reading.heart_rate_bpm = pulse.and_then(|(bpm, segment)| {
            (activity_view.stationary_segment(now) == Some(segment)).then_some(bpm)
        });
        let deadline = activity_deadline
            .into_iter()
            .chain(pulse_deadline)
            .fold(clock.next, Instant::min);
        Ok((reading, deadline))
    });
    if let Some(touch) = &mut touch {
        if let Err(error) = touch.request_stop() {
            eprintln!("smartwatch touch stop: {error:?}");
        }
    }
    let mut imu_error = None;
    let mut optical_error = None;
    loop {
        if let Err(error) = activity.stop() {
            imu_error.get_or_insert(error);
        }
        if let Err(ppg::JoinError::Fault(fault)) = optical.stop() {
            optical_error.get_or_insert(fault);
        }
        if activity.is_quiescent() && optical.is_quiescent() {
            break;
        }
        // The retained owner sender keeps this wait point open during teardown.
        let _ = inbox.wait(Some(RETIRE_RETRY));
    }
    if let Some(error) = imu_error {
        eprintln!("smartwatch IMU join: {error:?}");
    }
    if let Some(fault) = optical_error {
        eprintln!("smartwatch optical join: {fault:?}");
    }
    if let Some(touch) = &mut touch {
        if let Err(error) = touch.join() {
            if matches!(&result, Err(Failure::TouchClosed)) {
                return Err(Failure::Touch(error));
            }
            eprintln!("smartwatch touch join: {error:?}");
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn activity_updates_do_not_refresh_clock_or_battery_early() {
        let start = Instant::now();
        let reads = Cell::new(0);
        let mut clock = ClockCache {
            reading: Snapshot::default(),
            next: start,
        };
        for us in [0, 40_000, 80_000, 120_000, 60_000_000] {
            let now = start + Duration::from_micros(us);
            clock.refresh(now, || {
                reads.set(reads.get() + 1);
                (
                    Snapshot {
                        battery_percent: Some(52),
                        ..Snapshot::default()
                    },
                    now + Duration::from_secs(60),
                )
            });
            assert_eq!(clock.reading.battery_percent, Some(52));
            assert_eq!(reads.get(), if us < 60_000_000 { 1 } else { 2 });
        }
    }

    #[test]
    fn refresh_coalesces_and_touch_retirement_survives_another_sender() {
        let (sender, inbox) = messaging::bounded(1);
        let updates = Updates {
            sender,
            signals: Arc::new(Signals::default()),
        };
        updates.notify();
        updates.notify();
        let source = TouchInput {
            updates: updates.clone(),
            missed: false,
        };
        // Dropping the actual touch callback must be visible even with the
        // health sender alive and an already-full inbox.
        drop(source);
        assert!(updates.signals.touch_closed.load(Ordering::Acquire));
        assert!(matches!(inbox.try_recv(), Ok(OwnerEvent::Refresh)));
        assert!(inbox.try_recv().is_err());
    }
}
