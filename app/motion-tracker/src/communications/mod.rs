//! One task steps the communications sessions under a single TLS identity lease.
mod aiding;
mod export;
mod probe;
mod publication;
mod radio;
mod remote;
mod uplink;
mod wire;

pub(super) use aiding::Config as AidingConfig;
pub(super) use export::Capture;
pub(super) use remote::{Key, Relays, Tile, Zoom, DIRECT_RELAY_AVAILABLE, SIDE};
pub(super) use uplink::{Collector, Config as CellularConfig, Endpoint};
pub(super) use wire::write_usb;

use crate::tracker::Snapshot;
use aiding::Aiding;
use navigation::observations::FixedReader;
use remote::{Reply, Response};
use std::cell::OnceCell;
use std::io;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const ACTIVE_POLL: Duration = Duration::from_millis(15);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkStatus {
    Idle,
    Pairing,
    Paired,
    Connected,
    Unavailable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct View {
    pub link: LinkStatus,
    pub key: Option<[u8; 32]>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            link: LinkStatus::Idle,
            key: None,
        }
    }
}

pub enum Pairing {
    Start,
    Cancel,
}

#[derive(Default)]
struct Shared {
    stopping: bool,
    pairing: Option<Pairing>,
    view: View,
    tile_request: Option<Key>,
    tile: Option<Tile>,
}

#[derive(Clone)]
pub(super) struct Telemetry {
    // Keep both inputs if spawning fails or communications restarts. The seed
    // belongs to the GNSS session, which outlives an individual transport.
    inputs: Arc<Mutex<Inputs>>,
    capture: Arc<Capture>,
    interval: Duration,
}

struct Inputs {
    readings: FixedReader<2>,
    time: Option<Aiding>,
}

impl Telemetry {
    pub fn new(
        readings: FixedReader<2>,
        aiding: Option<gnss::AidingHandle>,
        capture: Arc<Capture>,
        interval: Duration,
        config: Option<AidingConfig>,
    ) -> Self {
        let requested = config.is_some();
        let time = aiding.and_then(|client| Aiding::new(client, Instant::now(), config));
        if requested && time.is_none() {
            log::warn!("motion-tracker aiding unavailable");
        }
        Self {
            inputs: Arc::new(Mutex::new(Inputs { readings, time })),
            capture,
            interval,
        }
    }

    fn snapshot(&self, readings: &mut FixedReader<2>, now: Instant) -> Snapshot {
        let mut snapshot = Snapshot::from(readings.snapshot(now));
        snapshot.clock = self.capture.clock();
        snapshot
    }
}

pub struct Communications {
    shared: Arc<Mutex<Shared>>,
    task: Option<JoinHandle<io::Result<()>>>,
}

impl Communications {
    pub fn start(
        pair: bool,
        cellular: Option<CellularConfig>,
        relays: Relays,
        telemetry: Telemetry,
        mut notify: impl FnMut() + Send + 'static,
    ) -> io::Result<Self> {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let incoming = shared.clone();
        let task = thread::Builder::new()
            .name("tracker-links".into())
            .stack_size(23 * 1024)
            .spawn(move || {
                let result = run(&incoming, pair, cellular, relays, telemetry, &mut notify);
                if let Err(error) = &result {
                    incoming.lock().unwrap().view = unavailable();
                    notify();
                    log::error!("motion-tracker communications stopped: {error}");
                }
                result
            })?;
        Ok(Self {
            shared,
            task: Some(task),
        })
    }

    pub fn pair(&self, command: Pairing) {
        self.shared.lock().unwrap().pairing = Some(command);
        self.task.as_ref().unwrap().thread().unpark();
    }

    pub fn view(&self, previous: View) -> View {
        if self.task.as_ref().is_some_and(JoinHandle::is_finished) {
            return unavailable();
        }
        self.shared
            .try_lock()
            .map_or(previous, |shared| shared.view)
    }

    pub fn map(&self, wanted: Option<Key>) -> Option<Tile> {
        let Ok(mut shared) = self.shared.try_lock() else {
            return None;
        };
        let tile = shared.tile.take();
        let wanted = wanted.filter(|key| tile.as_ref().is_none_or(|tile| tile.key != *key));
        if shared.tile_request != wanted {
            shared.tile_request = wanted;
            self.task.as_ref().unwrap().thread().unpark();
        }
        tile
    }

    pub fn stop(&mut self) -> io::Result<()> {
        if let Some(task) = self.task.take() {
            self.shared.lock().unwrap().stopping = true;
            task.thread().unpark();
            return task
                .join()
                .map_err(|_| io::Error::other("tracker links task panicked"))?;
        }
        Ok(())
    }
}

fn unavailable() -> View {
    View {
        link: LinkStatus::Unavailable,
        key: None,
    }
}

impl Drop for Communications {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn tls_identity(slot: &OnceCell<tls::Identity>) -> io::Result<&tls::Identity> {
    if slot.get().is_none() {
        let identity = tls::open().map_err(|error| io::Error::other(format!("TLS: {error:?}")))?;
        let _ = slot.set(identity);
    }
    Ok(slot.get().unwrap())
}

fn run(
    shared: &Mutex<Shared>,
    pair: bool,
    cellular: Option<CellularConfig>,
    relays: Relays,
    telemetry: Telemetry,
    notify: &mut impl FnMut(),
) -> io::Result<()> {
    // Pairing from the display can spawn this worker after the display has
    // taken its fixed background priority.
    match execution::configure_current(execution::Priority::Normal) {
        Ok(()) | Err(execution::Error::Unsupported) => {}
        Err(error) => {
            return Err(io::Error::other(format!(
                "tracker links priority: {error:?}"
            )))
        }
    }
    telemetry.capture.register_owner();
    let metered = cellular.is_some();
    let collector = cellular.as_ref().and_then(|config| config.collector);
    let mut modem = cellular.and_then(|config| match uplink::Modem::start(config) {
        Ok(modem) => Some(modem),
        Err(error) => {
            log::warn!("motion-tracker cellular disabled: {error}");
            None
        }
    });
    // A failed requested modem is not permission to use an ambient IP route.
    let relays = if metered && modem.is_none() {
        Relays::default()
    } else {
        relays
    };
    let mut inputs = telemetry.inputs.lock().unwrap();
    serve(
        shared,
        pair,
        modem.as_ref().map(|modem| (modem, collector)),
        relays,
        &telemetry,
        &mut inputs,
        notify,
    );
    // The transports and their shared TLS identity have left scope.
    modem.as_mut().map_or(Ok(()), uplink::Modem::stop)
}

fn serve(
    shared: &Mutex<Shared>,
    pair: bool,
    modem: Option<(&uplink::Modem, Option<uplink::Collector>)>,
    relays: Relays,
    telemetry: &Telemetry,
    inputs: &mut Inputs,
    notify: &mut impl FnMut(),
) {
    let identity = OnceCell::new();
    let mut radio: Option<radio::Output<'_, _>> = None;
    let Inputs { readings, time } = inputs;
    if let Some(seed) = time.as_mut() {
        seed.source_restarted(Instant::now());
    }
    let mut requests = remote::Requests::new(relays, Instant::now());
    let mut next_radio = Instant::now();
    let mut upload = None;
    let mut retry = uplink::Retry::new();
    let mut retry_pending = false;
    let mut link_generation = 0;
    let mut pairing_failed = false;
    let mut command = pair.then_some(Pairing::Start);
    let mut next_report = Instant::now();
    let mut cellular = modem.and_then(|(modem, collector)| {
        collector.map(|collector| {
            (
                collector.endpoint,
                modem,
                uplink::Reports::new(collector.interval, Instant::now()),
            )
        })
    });
    let mut cellular_status = None;
    let mut reported_failure = false;

    loop {
        let (pair, tile) = {
            let mut inbox = shared.lock().unwrap();
            if inbox.stopping {
                break;
            }
            let tile = inbox
                .tile_request
                .filter(|key| inbox.tile.as_ref().is_none_or(|tile| tile.key != *key));
            (inbox.pairing.take().or(command.take()), tile)
        };
        let now = Instant::now();
        let incoming = modem.map(|(modem, _)| modem.receive());
        let link_changed = incoming.as_ref().is_some_and(|(_, generation, _)| {
            let changed = *generation != link_generation;
            link_generation = *generation;
            changed
        });
        let time_route_online = match incoming.as_ref() {
            Some((status, _, _)) => {
                let online = matches!(status, cellular::Status::Online { .. });
                if (link_changed || !online) && requests.retire_aiding() {
                    if let Some(seed) = time.as_mut() {
                        seed.unavailable(now);
                    }
                }
                online
            }
            None => DIRECT_RELAY_AVAILABLE,
        };
        if let Some((status, _, _)) = incoming.as_ref() {
            if cellular_status != Some(*status) {
                log::info!("motion-tracker cellular {status:?}");
                cellular_status = Some(*status);
            }
        }
        if radio.as_ref().is_some_and(|output| output.expired(now)) {
            radio = None;
        }
        if let Some(pair) = pair {
            pairing_failed = false;
            next_radio = now;
            match pair {
                Pairing::Cancel => radio = None,
                Pairing::Start => match radio.as_mut() {
                    Some(output) => output.show_pairing_code(),
                    None => match tls_identity(&identity)
                        .and_then(|identity| radio::pair(identity, &telemetry.capture))
                    {
                        Ok(output) => radio = Some(output),
                        Err(error) => {
                            log::warn!("motion-tracker pairing: {error}");
                            pairing_failed = true;
                        }
                    },
                },
            }
        }
        let reporting = radio.as_ref().is_some_and(radio::Output::live);
        let fault = !reported_failure && telemetry.capture.failed();
        reported_failure |= fault;
        let sample = (reporting && (fault || now >= next_report)).then(|| {
            next_report = now + telemetry.interval;
            telemetry.snapshot(readings, now)
        });
        requests.select(tile, now);
        let mut phone_tile = None;
        let view = match radio.as_mut() {
            Some(output) => {
                let samples_ready = telemetry.capture.take_ready();
                if output.take_ready() || samples_ready || now >= next_radio {
                    phone_tile = output.service(now, requests.phone_request());
                    next_radio = output.next_service(now + ACTIVE_POLL);
                }
                if let Some(snapshot) = &sample {
                    output.offer(snapshot, now, requests.phone_request());
                }
                if output.live() {
                    View {
                        link: LinkStatus::Connected,
                        key: None,
                    }
                } else if output.paired() {
                    View {
                        link: LinkStatus::Paired,
                        key: None,
                    }
                } else {
                    View {
                        link: LinkStatus::Pairing,
                        key: Some(*output.key()),
                    }
                }
            }
            None if pairing_failed => unavailable(),
            None => View::default(),
        };
        let previous = std::mem::replace(&mut shared.lock().unwrap().view, view);
        if view != previous {
            notify();
        }
        if let Some((collector, modem, reports)) = &mut cellular {
            let (_, generation, socket) = incoming.unwrap();
            if link_changed {
                upload = None;
                reports.reset_stream();
                retry = uplink::Retry::new();
                retry_pending = false;
            }
            let progress = if let Some(socket) = socket {
                tls_identity(&identity)
                    .and_then(|identity| uplink::Upload::open(identity, socket, *collector))
                    .map(|connection| {
                        upload = Some(connection);
                        reports.reset_stream();
                        false
                    })
            } else {
                upload.as_mut().map_or(Ok(false), |connection| {
                    connection.service(reports, |now| telemetry.snapshot(readings, now))
                })
            };
            match progress {
                Ok(true) => retry = uplink::Retry::new(),
                Ok(false) => {}
                Err(error) => {
                    log::warn!("motion-tracker collector retry: {error}");
                    upload = None;
                    reports.reset_stream();
                    retry.later();
                    retry_pending = true;
                }
            }
            if retry_pending && now >= retry.next {
                modem.request_socket(generation);
                retry_pending = false;
            }
        }
        if let Some(seed) = time.as_mut() {
            // This observation retires time-only initialization; orbit assistance
            // remains useful after receiver UTC is available.
            seed.service(Instant::now(), telemetry.capture.clock().is_some());
        }
        requests.artifact(time.as_ref().and_then(Aiding::artifact_request));
        match requests.service(
            || tls_identity(&identity),
            view.link == LinkStatus::Connected,
            phone_tile,
            time.as_ref()
                .and_then(Aiding::query_at)
                .filter(|_| time_route_online),
            Instant::now(),
        ) {
            Some(Reply::TimeStarted) => {
                if let Some(seed) = time.as_mut() {
                    seed.source_started(modem.is_some());
                }
            }
            Some(Reply::Tile(Response::Tile(tile))) => {
                let mut inbox = shared.lock().unwrap();
                if inbox.tile_request == Some(tile.key) {
                    inbox.tile = Some(tile);
                    drop(inbox);
                    notify();
                }
            }
            Some(Reply::Time(sample)) => {
                if let Some(seed) = time.as_mut() {
                    match sample {
                        Some(sample) => seed.offer(
                            sample.sample,
                            sample.started_us,
                            sample.received_us,
                            Instant::now(),
                        ),
                        None => seed.unavailable(Instant::now()),
                    }
                }
            }
            Some(Reply::Artifact(downloaded)) => {
                if let Some(seed) = time.as_mut() {
                    match downloaded {
                        Some(downloaded) => seed.offer_artifact(downloaded, Instant::now()),
                        None => seed.unavailable(Instant::now()),
                    }
                }
            }
            _ => {}
        }
        let mut wake = reporting.then_some(next_report);
        let active_radio = radio.as_ref().is_some_and(radio::Output::active);
        if radio.is_some() && !active_radio {
            wake = Some(wake.map_or(next_radio, |deadline| deadline.min(next_radio)));
        }
        if active_radio || upload.is_some() {
            let poll = Instant::now() + ACTIVE_POLL;
            wake = Some(wake.map_or(poll, |deadline| deadline.min(poll)));
        }
        if retry_pending {
            wake = Some(wake.map_or(retry.next, |deadline| deadline.min(retry.next)));
        }
        if let Some(deadline) = requests.next_service(
            Instant::now() + ACTIVE_POLL,
            view.link == LinkStatus::Connected,
            time.as_ref()
                .and_then(Aiding::query_at)
                .filter(|_| time_route_online),
        ) {
            wake = Some(wake.map_or(deadline, |wake| wake.min(deadline)));
        }
        if let Some(deadline) = time
            .as_ref()
            .and_then(|seed| seed.next_service(Instant::now() + ACTIVE_POLL))
        {
            wake = Some(wake.map_or(deadline, |wake| wake.min(deadline)));
        }
        match wake {
            Some(deadline) => {
                thread::park_timeout(deadline.saturating_duration_since(Instant::now()))
            }
            None => thread::park(),
        }
    }
}
