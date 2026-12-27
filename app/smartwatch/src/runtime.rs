//! Portable composition and joined retirement of the watch capabilities.
use crate::{
    Action, Failure, OwnerEvent, Snapshot, Watch,
    alerts::Alerts,
    history::{HistoryState, HistoryView, Recent, Reply, Schedule, Storage},
    peer::{self, WatchPeer},
};
use battery::Device as _;
use connectivity::ble::{self, Listener, Pairing};
use display::Device as _;
use health_service::sources::{self, Faults, Retirement};
use os::clock::Control as _;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::TrySendError,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use touch::{Device as _, Session as _};

fn centi_celsius(temperature: f32) -> Option<i16> {
    let centi = (temperature * 100.0).round();
    (centi.is_finite() && (f32::from(i16::MIN)..=f32::from(i16::MAX)).contains(&centi))
        .then_some(centi as i16)
}

fn report_health_faults(previous: &mut Faults, current: Faults) {
    if *previous != current {
        eprintln!("smartwatch health: {current:?}");
        *previous = current;
    }
}

fn wall_report() -> (Option<u64>, Instant) {
    let wall = SystemTime::now().duration_since(UNIX_EPOCH).ok();
    let next = Instant::now()
        + wall.map_or(Duration::from_secs(60), |time| {
            Duration::from_secs(60 - time.as_secs() % 60)
                .saturating_sub(Duration::from_nanos(u64::from(time.subsec_nanos())))
        });
    (wall.map(|time| time.as_secs() / 60), next)
}

fn clock_report() -> (Snapshot, Instant) {
    let (utc_minute, next) = wall_report();
    let reading = Snapshot {
        utc_minute,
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

    fn refresh_wall(&mut self) {
        (self.reading.utc_minute, self.next) = wall_report();
    }
}

#[derive(Default)]
struct Signals {
    refresh_pending: AtomicBool,
    touch_closed: AtomicBool,
}

#[derive(Clone)]
pub struct Updates {
    sender: messaging::Sender<OwnerEvent>,
    signals: Arc<Signals>,
}

impl Updates {
    pub fn notify(&self) {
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

/// Construct the watch owner's existing bounded inbox and readiness hint.
/// The selected transport or a qualification listener uses the same wake.
pub fn events() -> (Updates, messaging::Inbox<OwnerEvent>) {
    let (sender, inbox) = messaging::bounded(16);
    (
        Updates {
            sender,
            signals: Arc::new(Signals::default()),
        },
        inbox,
    )
}

/// Normal entry uses only commissioned protected credentials and the selected
/// real BLE/TLS providers. Local watch operation remains available otherwise.
pub fn run() -> Result<(), Failure> {
    run_with_providers(settings::open_credentials, tls::open)
}

/// Compose the same product with caller-supplied credential and TLS providers.
/// The credential store must satisfy the normal protected-custody policy.
pub fn run_with_providers<C: settings::CredentialStore>(
    open_credentials: impl FnOnce() -> Result<C, settings::Error>,
    open_tls: impl FnOnce() -> Result<tls::Identity, tls::Error>,
) -> Result<(), Failure> {
    let (updates, inbox) = events();
    let mut key = [0; 32];
    let prepared = (|| {
        if !ble::AVAILABLE {
            return None;
        }
        let mut credentials = open_credentials().ok()?;
        if !peer::commissioned_key(&mut credentials, &mut key) {
            return None;
        }
        let mut identity = open_tls().ok()?;
        identity.reserve_connection_buffers(1).ok()?;
        let signal = updates.clone();
        let listener = peer::listen(move || signal.notify()).ok()?;
        Some((identity, listener))
    })();
    let (identity, listener) = match prepared {
        Some((identity, listener)) => (Some(identity), Some(listener)),
        None => (None, None),
    };
    let pairing = listener
        .zip(identity.as_ref())
        .and_then(|(listener, identity)| {
            Pairing::with_key(listener, identity, &key, peer::lease(), false).ok()
        });
    key.fill(0);
    run_with_pairing(updates, inbox, pairing)
}

/// Same watch owner with a supplied authenticated connection factory. A test
/// may supply its own listener, while the actual entry above selects BLE.
pub fn run_with_pairing<L: Listener>(
    updates: Updates,
    inbox: messaging::Inbox<OwnerEvent>,
    pairing: Option<Pairing<'_, L>>,
) -> Result<(), Failure> {
    let display = device::display::primary_display()
        .open()
        .map_err(Failure::Display)?;
    let mut watch = Watch::new(display).map_err(Failure::Display)?;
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
    let health_updates = updates.clone();
    let mut health = sources::start(
        device::imu(),
        device::ppg(),
        device::temperature(),
        move || health_updates.notify(),
    );
    let mut health_faults = Faults::default();
    report_health_faults(&mut health_faults, health.faults());
    let mut clock = ClockCache {
        reading: Snapshot::default(),
        next: Instant::now(),
    };
    let mut control = os::clock::open();
    let mut alerts = Alerts::default();
    let mut peer = pairing.map(WatchPeer::new);
    let mut history_state = HistoryState::Unavailable;
    let mut range = None;
    let mut recent = Recent::default();
    let mut schedule: Option<Schedule> = None;
    let mut storage = match flash::open() {
        Ok(partition) => {
            let id = settings::open()
                .ok()
                .and_then(|mut store| peer::history_id(&mut store));
            let signal = updates.clone();
            let storage =
                id.and_then(|id| Storage::start(partition, id, move || signal.notify()).ok());
            history_state = if storage.is_some() {
                HistoryState::Starting
            } else {
                HistoryState::Failed
            };
            storage
        }
        Err(flash::Error::Unsupported) => None,
        Err(_) => {
            history_state = HistoryState::Failed;
            None
        }
    };
    let result = watch.run(&inbox, |action| {
        updates
            .signals
            .refresh_pending
            .store(false, Ordering::Release);
        if touch.is_some() && updates.signals.touch_closed.load(Ordering::Acquire) {
            return Err(Failure::TouchClosed);
        }
        let now = Instant::now();
        let wall = SystemTime::now();
        // Apply a local revocation before advancing any transport or storage reply.
        match action {
            Some(Action::Alarm(displayed)) => {
                let _ = alerts.alarm_action(displayed, wall);
            }
            Some(Action::Dismiss(key)) => {
                if let Some(peer) = &mut peer {
                    peer.dismiss(key, &mut alerts, now);
                }
            }
            Some(Action::History {
                peer: owner,
                granted,
            }) => {
                if let Some(peer) = &mut peer {
                    peer.sync_action(owner, granted, range, now);
                }
            }
            None => {}
        }
        if let Some(storage) = &mut storage {
            // At most two in-flight commands/replies and one terminal result.
            for _ in 0..3 {
                match storage.poll() {
                    Some(Reply::Ready {
                        range: opened,
                        full,
                        recent: recovered,
                    }) => {
                        recent = recovered;
                        range = Some(opened);
                        if opened.identity_ambiguous {
                            history_state = HistoryState::Failed;
                        } else if full {
                            history_state = HistoryState::Full;
                        } else {
                            history_state = HistoryState::Ready;
                            schedule = Some(Schedule::new(now));
                        }
                    }
                    Some(Reply::Commit {
                        sequence,
                        point,
                        result: Ok((_, committed, full)),
                    }) => {
                        recent.push(Some(point));
                        range = Some(committed);
                        if let Some(schedule) = &mut schedule {
                            schedule.committed(sequence);
                        }
                        if full {
                            history_state = HistoryState::Full;
                            schedule = None;
                        }
                    }
                    Some(Reply::Commit {
                        result: Err(recording::Error::Full),
                        ..
                    }) => {
                        history_state = HistoryState::Full;
                        schedule = None;
                    }
                    Some(Reply::Commit {
                        result: Err(error), ..
                    }) => {
                        eprintln!("smartwatch history write: {error:?}");
                        history_state = HistoryState::Failed;
                        schedule = None;
                        range = None;
                    }
                    Some(Reply::Read { demand, result }) => {
                        if let Some(peer) = &mut peer {
                            peer.history_reply(demand, result, now);
                        }
                    }
                    Some(Reply::Retired(error)) => {
                        eprintln!("smartwatch history: {error:?}");
                        history_state = HistoryState::Failed;
                        schedule = None;
                        range = None;
                    }
                    None => break,
                }
            }
        }
        if let Some(active) = &mut peer {
            // Invalidate grant when the storage can no longer supply known records.
            if range.is_none() {
                let (owner, granted) = active.view();
                if let Some(owner) = owner.filter(|_| granted) {
                    active.sync_action(owner, true, None, now);
                }
            }
            if active.expired(now) {
                peer = None;
                alerts.observe_peer(None);
            } else if active.service(now, wall, &mut alerts, storage.as_mut(), |time| {
                control.as_mut().map_err(|error| *error)?.set(time)
            }) {
                clock.refresh_wall();
            }
        }
        let now = Instant::now();
        clock.refresh(now, clock_report);
        let observations = health.reading(now);
        report_health_faults(&mut health_faults, health.faults());
        let mut reading = clock.reading;
        reading.temperature_centi_c = observations.skin_temperature_c.and_then(centi_celsius);
        reading.steps = observations.steps;
        reading.heart_rate_bpm = observations.pulse_bpm;
        let alarm_deadline = alerts
            .advance_alarm(SystemTime::now())
            .map(|delay| Instant::now() + delay);
        (
            reading.connected,
            reading.unread_notifications,
            reading.notice,
            reading.alarm,
        ) = alerts.view();
        let (owner, granted) = peer.as_ref().map_or((None, false), WatchPeer::view);
        reading.recent_history = recent;
        reading.history = HistoryView {
            state: history_state,
            peer: owner.filter(|_| range.is_some()),
            granted,
        };
        if let (Some(schedule), Some(storage)) = (&mut schedule, &mut storage) {
            if let Some(summary) = schedule.due(now, imu::monotonic_us(), reading) {
                let _ = storage.commit(summary);
            }
        }
        let deadline = observations
            .next_deadline
            .into_iter()
            .chain(alarm_deadline)
            .chain(peer.as_ref().map(WatchPeer::deadline))
            .chain(schedule.as_ref().map(Schedule::deadline))
            .fold(clock.next, Instant::min);
        Ok((reading, deadline))
    });
    drop(peer);
    if let Some(touch) = &mut touch {
        if let Err(error) = touch.request_stop() {
            eprintln!("smartwatch touch stop: {error:?}");
        }
    }
    loop {
        match health.retire() {
            Retirement::Pending(next) => {
                // Retain the app's single wait point during teardown.
                let _ = inbox.wait(Some(next.saturating_duration_since(Instant::now())));
            }
            Retirement::Complete(faults) => {
                report_health_faults(&mut health_faults, faults);
                break;
            }
        }
    }
    if let Some(storage) = &mut storage {
        if let Err(error) = storage.stop() {
            eprintln!("smartwatch history join: {error:?}");
        }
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
    fn unavailable_or_unsupported_selected_imu_stays_inactive() {
        // The normal host has no selected sensors. The explicit mock IMU
        // offers only 100 Hz, which cannot meet the health cadence.
        let mut health =
            sources::start(device::imu(), device::ppg(), device::temperature(), || {
                panic!("an unsupported source woke the owner")
            });
        let reading = health.reading(Instant::now());
        assert_eq!(reading.steps, None);
        assert!(reading.next_deadline.is_none());
        use imu::Device as _;
        let expected = device::imu()
            .default_config()
            .is_ok()
            .then_some(imu::DeviceError::Unsupported);
        assert_eq!(health.faults().imu, expected);
        assert!(matches!(health.retire(), Retirement::Complete(faults) if faults.imu == expected));
        assert_eq!(health.reading(Instant::now()).steps, None);
    }

    #[test]
    fn temperature_uses_signed_centi_degrees_for_the_watch() {
        assert_eq!(centi_celsius(-0.5), Some(-50));
        assert_eq!(centi_celsius(f32::NAN), None);
        assert_eq!(centi_celsius(400.0), None);
    }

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
