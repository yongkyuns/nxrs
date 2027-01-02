//! Motion Tracker's communications workflow and endpoint ownership.
//! The product coordinates BLE, cellular summaries and map routing on one worker.
mod aiding;
mod identity;
mod remote;
#[cfg(test)]
mod tests;
mod uplink;

use crate::error::CommunicationsError as Error;
use aiding::Aiding;
pub(super) use aiding::Config as AidingConfig;
use connectivity::ble::{BleServices, BleStatus, BleView, Service, Uuid};
use connectivity::{Endpoint, Route, RoutePolicy, Session as _, WifiAuth};
use logging::log;
use maps::wire::Response;
use maps::{Key, Tile};
use navigation::observations::ObservationReader;
use navigation::telemetry::{
    radio, Capture, CaptureBudget, CaptureConfig, CaptureView, Position, Snapshot,
};
pub(super) use remote::Relays;
use remote::Reply;
use std::cell::OnceCell;
use std::io;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
pub use uplink::Collector;
pub(super) use uplink::GatewayLogs;

#[derive(Clone)]
pub enum IpConfig {
    System,
    Wifi {
        ssid: String,
        password: Option<Arc<str>>,
        cellular_apn: Option<String>,
    },
    Cellular {
        apn: String,
    },
}

impl IpConfig {
    fn selected(&self, ingress: bool) -> connectivity::Config<'_> {
        match self {
            Self::System => connectivity::Config::System,
            Self::Wifi {
                ssid,
                password,
                cellular_apn,
            } => {
                let auth = password.as_ref().map_or(WifiAuth::Open, |password| {
                    WifiAuth::Wpa2Personal(password.as_bytes())
                });
                match cellular_apn {
                    Some(apn) => connectivity::Config::WifiCellular {
                        ssid: ssid.as_bytes(),
                        auth,
                        apn,
                        ingress,
                    },
                    None => connectivity::Config::Wifi {
                        ssid: ssid.as_bytes(),
                        auth,
                    },
                }
            }
            Self::Cellular { apn } => connectivity::Config::Cellular { apn, ingress },
        }
    }
}

const ACTIVE_POLL: Duration = Duration::from_millis(15);
const MAX_REPORT_INTERVAL: Duration = Duration::from_secs(86_400);

pub fn config(
    pair_on_start: bool,
    allow_ble: bool,
    ip: IpConfig,
    collector: Option<Collector>,
    relays: Relays,
) -> Config {
    let service = |base| Service {
        uuid: uuid(base),
        ingress: uuid(base + 1),
        egress: uuid(base + 2),
    };
    Config {
        ble: BleServices {
            legacy: service(0),
            notifications: Some(service(0x20)),
        },
        pair_on_start,
        resume_on_start: false,
        remembered: None,
        update: None,
        firmware_version: None,
        retire_radio: false,
        allow_ble,
        ip,
        collector,
        relays,
        names: Names {
            product: "motion-tracker",
            worker: "tracker-comms",
        },
    }
}

fn uuid(last: u8) -> Uuid {
    Uuid([
        0x3c, 0xb1, 0xde, 0x6e, 0xa9, 0x55, 0x49, 0xb7, 0xbe, 0x4f, 0xc4, 0x57, 0x2d, 0x3f, 0x34,
        last,
    ])
}

pub fn capture(
    scales: [Option<[u32; 2]>; 2],
    imu_rates_millihz: [Option<u32>; 2],
    temperature_sources: [bool; 2],
    reserve_export: bool,
) -> CaptureConfig {
    CaptureConfig {
        scales,
        imu_rates_millihz,
        temperature_sources,
        // The selected product profiles configure a 500 ms navigation period.
        // This is a product assumption, not a rate discovered by the GNSS HAL.
        gnss_rate_millihz: 2_000,
        reserve_export,
        budget: CaptureBudget {
            max_requested_bytes: 44 * 1024,
            stall_ms: 4_500,
            burst_records: 64,
        },
    }
}

/// Human-readable labels for diagnostics and the existing execution owners.
#[derive(Clone, Copy)]
pub struct Names {
    pub product: &'static str,
    pub worker: &'static str,
}

impl Default for Names {
    fn default() -> Self {
        Self {
            product: "telemetry",
            worker: "telemetry-links",
        }
    }
}

/// Connections selected by the application. Supplying a tile relay admits its
/// use; the application decides whether the underlying network may carry maps.
#[derive(Clone)]
pub struct Config {
    pub ble: BleServices,
    pub pair_on_start: bool,
    pub resume_on_start: bool,
    pub remembered: Option<Arc<crate::pairing::Key>>,
    pub update: Option<firmware_update::Upload<boot::Staged>>,
    pub firmware_version: Option<[u8; 8]>,
    pub retire_radio: bool,
    allow_ble: bool,
    pub ip: IpConfig,
    pub collector: Option<Collector>,
    pub relays: Relays,
    pub names: Names,
}

pub enum Pairing {
    Start,
    Resume,
    Cancel,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct RadioState {
    pub view: BleView,
    pub listening: bool,
}

#[derive(Default)]
struct Shared {
    stopping: bool,
    pairing: Option<Pairing>,
    radio_state: RadioState,
    tile_request: Option<Key>,
    tile: Option<Tile>,
    // A qualified reference from the app's existing clock owner. Its original
    // monotonic expiry survives this handoff and is checked before submission.
    aiding_time: Option<gnss::aiding::TimeAid>,
    // Ownership handoff only: populated before spawn and after the worker exits.
    // The running worker reads its endpoint outside this control-state mutex.
    telemetry: Option<Telemetry>,
}

pub struct Telemetry {
    pub readings: ObservationReader<2>,
    pub capture: Capture,
    position: Option<navigation::PositionReader>,
    pub interval: Duration,
    logs: Option<crate::diagnostics::Logs>,
    gateway_logs: Option<Box<GatewayLogs>>,
    replay: Option<telemetry::logs::persistent::Replay>,
    // The GNSS session outlives a joined communications restart. Keep its
    // request client and spent source budget with the moved telemetry owner.
    aiding: Option<Aiding>,
}

impl Telemetry {
    pub fn new(
        readings: ObservationReader<2>,
        capture: Capture,
        position: Option<navigation::PositionReader>,
        interval: Duration,
        logs: Option<crate::diagnostics::Logs>,
        gateway_logs: Option<Box<GatewayLogs>>,
        replay: Option<telemetry::logs::persistent::Replay>,
        aiding: Option<gnss::AidingHandle>,
        config: Option<AidingConfig>,
    ) -> Self {
        let requested = config.is_some();
        let aiding = aiding.and_then(|client| Aiding::new(client, Instant::now(), config));
        if requested && aiding.is_none() {
            log::warn!("motion-tracker aiding unavailable");
        }
        Self {
            readings,
            capture,
            position,
            interval,
            logs,
            gateway_logs,
            replay,
            aiding,
        }
    }

    fn snapshot_from(
        readings: &mut ObservationReader<2>,
        capture: &CaptureView,
        now: Instant,
    ) -> Snapshot {
        let mut snapshot = Snapshot::from(readings.snapshot(now));
        snapshot.clock = capture.clock();
        snapshot
    }

    #[cfg(test)]
    fn snapshot(&mut self, now: Instant) -> Snapshot {
        Self::snapshot_from(&mut self.readings, &self.capture.view(), now)
    }
}

struct TelemetryOwner<'a> {
    shared: &'a Mutex<Shared>,
    telemetry: Option<Telemetry>,
}

impl<'a> TelemetryOwner<'a> {
    fn take(shared: &'a Mutex<Shared>) -> Self {
        let telemetry = shared.lock().unwrap().telemetry.take();
        assert!(
            telemetry.is_some(),
            "communications reader already attached"
        );
        Self { shared, telemetry }
    }
}

impl Drop for TelemetryOwner<'_> {
    fn drop(&mut self) {
        // Even initialization failure or unwind closes admission before the
        // exclusive endpoint is handed back. A paused publisher may retire
        // later; the next joined owner continues bounded cleanup.
        if let Some(telemetry) = self.telemetry.as_mut() {
            telemetry.capture.finish();
            if let Some(logs) = telemetry.gateway_logs.as_mut() {
                logs.retire();
            }
        }
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .telemetry = self.telemetry.take();
    }
}

pub struct Communications {
    shared: Arc<Mutex<Shared>>,
    task: Option<JoinHandle<Result<(), Error>>>,
}

impl Communications {
    pub fn start(
        config: Config,
        telemetry: &mut Option<Telemetry>,
        mut notify: impl FnMut() + Send + 'static,
    ) -> Result<Self, Error> {
        if let Some(telemetry) = telemetry.as_ref() {
            validate_interval(telemetry.interval, "telemetry report interval")?;
        }
        if let Some(collector) = config.collector {
            validate_interval(collector.interval, "collector report interval")?;
        }
        // Include the measured CoreS3 radio/diagnostic peak in the shared
        // communications reservation, including summary and BLE-only work.
        const STACK_BYTES: usize = 21 * 1024;
        Self::start_owner(telemetry, move |incoming| {
            thread::Builder::new()
                .name(config.names.worker.into())
                .stack_size(STACK_BYTES)
                .spawn(move || {
                    let mut owner = TelemetryOwner::take(&incoming);
                    let product = config.names.product;
                    let result = run(
                        &incoming,
                        config,
                        owner.telemetry.as_mut().unwrap(),
                        &mut notify,
                    );
                    if let Err(error) = &result {
                        incoming.lock().unwrap().radio_state = RadioState {
                            view: unavailable(),
                            listening: false,
                        };
                        notify();
                        log::error!("{product} communications stopped: {error}");
                    }
                    result
                })
        })
    }

    fn start_owner(
        telemetry: &mut Option<Telemetry>,
        spawn: impl FnOnce(Arc<Mutex<Shared>>) -> io::Result<JoinHandle<Result<(), Error>>>,
    ) -> Result<Self, Error> {
        let owned = telemetry.take().ok_or(Error::ReaderInUse)?;
        let shared = Arc::new(Mutex::new(Shared {
            telemetry: Some(owned),
            ..Shared::default()
        }));
        match spawn(shared.clone()) {
            Ok(task) => Ok(Self {
                shared,
                task: Some(task),
            }),
            Err(error) => {
                *telemetry = shared.lock().unwrap().telemetry.take();
                Err(error.into())
            }
        }
    }

    /// Deliver the pairing request to the current worker, or join an exited
    /// worker and give its telemetry endpoints to the replacement.
    pub fn pair_or_start(
        links: &mut Option<Self>,
        telemetry: &mut Option<Telemetry>,
        start: impl FnOnce(&mut Option<Telemetry>) -> Result<Self, Error>,
    ) -> Result<(), Error> {
        if links
            .as_ref()
            .is_some_and(|links| links.pair(Pairing::Start))
        {
            return Ok(());
        }
        if let Some(mut exited) = links.take() {
            if let Err(error) = exited.stop() {
                log::warn!("motion-tracker communications worker exited: {error}");
            }
            *telemetry = exited.take_telemetry();
        }
        *links = Some(start(telemetry)?);
        Ok(())
    }

    /// Return false if the worker has already exited.
    pub fn pair(&self, command: Pairing) -> bool {
        let Some(task) = self.task.as_ref().filter(|task| !task.is_finished()) else {
            return false;
        };
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pairing = Some(command);
        task.thread().unpark();
        true
    }

    pub fn radio_state(&self, previous: RadioState) -> RadioState {
        if self.task.as_ref().is_none_or(JoinHandle::is_finished) {
            return RadioState {
                view: unavailable(),
                listening: false,
            };
        }
        self.shared
            .try_lock()
            .map_or(previous, |shared| shared.radio_state)
    }

    pub fn aiding_time(&self, time: Option<gnss::aiding::TimeAid>) {
        let Some(task) = self.task.as_ref().filter(|task| !task.is_finished()) else {
            return;
        };
        let mut shared = self.shared.lock().unwrap();
        if shared.aiding_time != time {
            shared.aiding_time = time;
            task.thread().unpark();
        }
    }

    pub fn map(&self, wanted: Option<Key>) -> Option<Tile> {
        let task = self.task.as_ref().filter(|task| !task.is_finished())?;
        let Ok(mut shared) = self.shared.try_lock() else {
            return None;
        };
        let tile = shared.tile.take();
        let wanted = wanted.filter(|key| tile.as_ref().is_none_or(|tile| tile.key != *key));
        if shared.tile_request != wanted {
            shared.tile_request = wanted;
            task.thread().unpark();
        }
        tile
    }

    pub fn request_stop(&self) {
        if let Some(task) = self.task.as_ref() {
            self.shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .stopping = true;
            task.thread().unpark();
        }
    }

    pub fn stop(&mut self) -> Result<(), Error> {
        self.request_stop();
        if let Some(task) = self.task.take() {
            return task.join().map_err(|_| Error::Panicked)?;
        }
        Ok(())
    }

    /// Recover the fixed reader only after joining its previous owner. A later
    /// start may reuse it without adding a subscriber or losing unread values.
    /// Capture can still be retiring a paused acquisition callback: the joined
    /// owner returns promptly and the next owner drains before opening an epoch.
    /// Full application shutdown joins acquisition before retiring this endpoint.
    pub fn take_telemetry(&mut self) -> Option<Telemetry> {
        if self.task.is_some() {
            return None;
        }
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .telemetry
            .take()
    }
}

fn validate_interval(interval: Duration, name: &'static str) -> Result<(), Error> {
    if interval.is_zero()
        || interval > MAX_REPORT_INTERVAL
        || Instant::now().checked_add(interval).is_none()
    {
        return Err(Error::InvalidInterval(name));
    }
    Ok(())
}

fn unavailable() -> BleView {
    BleView {
        link: BleStatus::Unavailable,
        key: None,
    }
}

impl Drop for Communications {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn run(
    shared: &Mutex<Shared>,
    mut config: Config,
    telemetry: &mut Telemetry,
    notify: &mut impl FnMut(),
) -> Result<(), Error> {
    // Pairing from the display can spawn this worker after the display has
    // taken its fixed background priority.
    match execution::configure_current(execution::Priority::Normal) {
        Ok(()) | Err(execution::Error::Unsupported) => {}
        Err(error) => return Err(Error::Priority(error)),
    }
    telemetry.capture.register_owner();
    if config.collector.is_some() && !tls::Identity::SUPPORTS_PINNED_CLIENT {
        log::warn!("{} collector TLS unavailable", config.names.product);
        config.collector = None;
    }
    let requested_ip = config.ip.selected(config.collector.is_some());
    let route = requested_ip.route();
    let owner = thread::current();
    let wake = move || owner.unpark();
    let mut link = match connectivity::open(requested_ip, wake.clone()) {
        Ok(link) => link,
        Err(error) => {
            log::warn!("{} {route:?} disabled: {error}", config.names.product);
            config.relays = Relays {
                map: None,
                time: config.relays.time.filter(|_| config.relays.phone_time),
                phone_time: config.relays.phone_time,
            };
            config.collector = None;
            connectivity::open(connectivity::Config::Offline, wake).map_err(Error::Connectivity)?
        }
    };
    let result = serve(shared, &config, &mut link, telemetry, notify);
    let stopped = link.stop().map_err(Error::Connectivity);
    result.and(stopped)
}

fn serve(
    shared: &Mutex<Shared>,
    config: &Config,
    ip: &mut impl connectivity::Session,
    telemetry: &mut Telemetry,
    notify: &mut impl FnMut(),
) -> Result<(), Error> {
    let identity = OnceCell::new();
    let capture_view = telemetry.capture.view();
    let capture = &mut telemetry.capture;
    let mut summaries = Summaries::new(telemetry.interval, Instant::now());
    let readings = &mut telemetry.readings;
    let logs = &mut telemetry.logs;
    let mut snapshot = |now| Telemetry::snapshot_from(readings, &capture_view, now);
    let position = &mut telemetry.position;
    let mut radio: Option<radio::Output<'_, _>> = None;
    let aiding = &mut telemetry.aiding;
    if let Some(seed) = aiding.as_mut() {
        seed.source_restarted(Instant::now());
    }
    let mut requests = remote::Requests::new(config.relays, Instant::now(), config.names.product);
    let mut next_radio = Instant::now();
    let mut pairing_failed = false;
    let mut command = if config.pair_on_start {
        Some(Pairing::Start)
    } else {
        config.resume_on_start.then_some(Pairing::Resume)
    };
    let mut resume_retry_at: Option<Instant> = None;
    let mut collector = config.collector.map(|collector| {
        uplink::Output::new(
            collector,
            Instant::now(),
            config.names.product,
            telemetry.gateway_logs.as_deref_mut(),
            telemetry.replay.as_mut(),
        )
    });
    // The relay shares one connection for maps and GNSS. A display can
    // start pairing while the collector or relay is already active.
    let connections = usize::from(config.allow_ble)
        + usize::from(collector.is_some())
        + usize::from(config.relays.map.is_some() || config.relays.time.is_some());
    let pinned = collector.is_some() || config.relays.map.is_some() || config.relays.time.is_some();
    let tls = || identity::get(&identity, connections, pinned, tls::open);
    let mut route_status = [None; 2];
    let mut reported_failure = false;

    let result = loop {
        let (mut pair, tile, local_time) = {
            let mut inbox = shared.lock().unwrap();
            if inbox.stopping {
                break Ok(());
            }
            let tile = inbox
                .tile_request
                .filter(|key| inbox.tile.as_ref().is_none_or(|tile| tile.key != *key));
            (
                inbox.pairing.take().or(command.take()),
                tile,
                inbox.aiding_time,
            )
        };
        capture.retire();
        let now = Instant::now();
        // The IP owner retains any fault alongside its route generation.
        let _ = ip.poll(now);
        let ingress = ip.take_ingress();
        // The product permits cellular summaries and bounded assistance, but
        // map tiles may use only Wi-Fi, system IP or the explicitly paired phone.
        let routes = ip.routes();
        let summary_route = routes.admit(RoutePolicy::AnyConfigured);
        let map_route = routes.admit(RoutePolicy::WifiOrSystem);
        let aiding_route = summary_route;
        if requests.set_routes(map_route, aiding_route) {
            if let Some(seed) = aiding.as_mut() {
                seed.unavailable(now);
            }
        }
        for (link, previous) in routes.states().zip(&mut route_status) {
            if matches!(link.route, Route::Wifi | Route::Cellular) && *previous != Some(link.status)
            {
                let name = if link.route == Route::Cellular {
                    "cellular"
                } else {
                    "wifi"
                };
                log::info!("{} {name} {:?}", config.names.product, link.status);
                if link.ready() && !link.bindable() {
                    log::warn!(
                        "{} {name} has no bindable IP interface",
                        config.names.product
                    );
                }
            }
            *previous = Some(link.status);
        }
        if radio.as_mut().is_some_and(|output| output.expire(now)) {
            capture.finish();
            radio = None;
            if pair.is_none() && config.remembered.is_some() {
                pair = Some(Pairing::Resume);
            }
        }
        if pair.is_none() && resume_retry_at.is_some_and(|deadline| now >= deadline) {
            pair = Some(Pairing::Resume);
        }
        if let Some(pair) = pair {
            pairing_failed = false;
            resume_retry_at = None;
            next_radio = now;
            match pair {
                Pairing::Cancel => {
                    capture.finish();
                    radio = None;
                }
                Pairing::Start | Pairing::Resume
                    if !connectivity::ble::AVAILABLE || !config.allow_ble =>
                {
                    pairing_failed = true;
                }
                Pairing::Start | Pairing::Resume => {
                    let reveal = matches!(pair, Pairing::Start);
                    match radio.as_mut() {
                        Some(output) if reveal => output.show_pairing_code(),
                        Some(_) => {}
                        None => {
                            let key = config.remembered.as_ref().map(|key| (key.bytes(), reveal));
                            match tls().map_err(Error::Tls).and_then(|identity| {
                                radio::pair_with_key(
                                    identity,
                                    config.ble,
                                    config.names.product,
                                    connectivity::ble::Wake::Thread(thread::current()),
                                    key,
                                )
                                .map_err(Error::Pairing)
                            }) {
                                Ok(output) => radio = Some(output),
                                Err(error) => {
                                    log::warn!("{} pairing: {error}", config.names.product);
                                    pairing_failed = true;
                                    if !reveal && config.remembered.is_some() {
                                        resume_retry_at = Some(now + Duration::from_secs(5));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if !reported_failure && capture.failed() {
            reported_failure = true;
            next_radio = now;
            // Retain the fault's report until the one-second allowance opens.
            // The observation reader owns the corresponding sticky state.
            summaries.sensor_failed();
        }
        requests.select(tile, now);
        let phone_request = requests.phone_request();
        let mut phone_tile = None;
        let view = match radio.as_mut() {
            Some(output) => {
                let capture_changed = capture.take_ready();
                if output.take_ready() || capture_changed || now >= next_radio {
                    phone_tile = output.service_with_command(
                        capture,
                        now,
                        phone_request,
                        || {
                            let selected = position.as_mut()?.latest()?;
                            Some(Position {
                                timestamp_us: selected.timestamp_us,
                                latitude_deg: selected.latitude_deg,
                                longitude_deg: selected.longitude_deg,
                                imu: (selected.imu_index + 1) as u8,
                                heading_deg: selected.heading_degrees(),
                            })
                        },
                        config.update.as_ref().map(|_| 9),
                        |connection, expires, progress| {
                            let update =
                                config.update.as_ref().ok_or(io::ErrorKind::Unsupported)?;
                            let mut check = |deadline, stalled| -> io::Result<()> {
                                if shared.lock().unwrap().stopping {
                                    return Err(io::ErrorKind::ConnectionAborted.into());
                                }
                                if Instant::now() >= expires || Instant::now() >= deadline {
                                    return Err(io::ErrorKind::TimedOut.into());
                                }
                                if stalled {
                                    progress()?;
                                    thread::park_timeout(ACTIVE_POLL);
                                }
                                Ok(())
                            };
                            let deadline = Instant::now() + Duration::from_secs(5);
                            let command =
                                firmware_update::request(connection, |_| check(deadline, true))?;
                            if &command == firmware_update::INFO_REQUEST {
                                let version =
                                    config.firmware_version.ok_or(io::ErrorKind::Unsupported)?;
                                return firmware_update::send_version(connection, version, |_| {
                                    check(deadline, true)
                                });
                            }
                            if &command != firmware_update::REQUEST {
                                return Err(io::ErrorKind::InvalidData.into());
                            }
                            log::info!("motion-tracker firmware upload started");
                            update.receive(
                                connection,
                                |_, deadline, stalled| check(deadline, stalled),
                                |reader, length| {
                                    boot::stage(reader, length).map_err(|error| {
                                        log::warn!("motion-tracker firmware staging: {error:?}");
                                        error.into()
                                    })
                                },
                            )?;
                            log::info!("motion-tracker firmware upload committed");
                            Ok(())
                        },
                    );
                    if config
                        .update
                        .as_ref()
                        .is_some_and(firmware_update::Upload::ready)
                    {
                        notify();
                        break Ok(());
                    }
                    let poll = now + ACTIVE_POLL;
                    next_radio = if phone_request.is_some() {
                        output.next_service(now, poll)
                    } else {
                        output.next_recording_service(now, poll)
                    };
                }
                let urgent = output.needs_tile_advertisement(phone_request);
                if output.live()
                    && summaries.due(now, urgent)
                    && output.offer(capture, now, urgent, || snapshot(now))
                {
                    summaries.accepted(now);
                    next_radio = now;
                }
                output.view()
            }
            None if pairing_failed || !config.allow_ble => unavailable(),
            None => BleView::default(),
        };
        let state = RadioState {
            view,
            listening: radio.as_ref().is_some_and(radio::Output::is_listening),
        };
        let previous = std::mem::replace(&mut shared.lock().unwrap().radio_state, state);
        if state != previous {
            notify();
        }
        let archive_admitted = !radio
            .as_ref()
            .is_some_and(|radio| radio.export_backlogged(capture));
        if let Some(output) = collector.as_mut() {
            output.service(summary_route, ingress, archive_admitted, now, tls, || {
                snapshot(now)
            });
        }
        if let Some(seed) = aiding.as_mut() {
            // Receiver UTC retires time-only initialization; orbital assistance
            // remains useful once the receiver knows time.
            seed.service(Instant::now(), capture_view.clock().is_some(), local_time);
        }
        requests.artifact(aiding.as_ref().and_then(Aiding::artifact_request));
        let time_route_online = if config.relays.phone_time {
            radio.as_ref().is_some_and(radio::Output::relay_ready)
        } else {
            aiding_route.is_some()
        };
        let phone_can_open =
            config.relays.phone_time && radio.as_ref().is_some_and(radio::Output::relay_available);
        let time_at = aiding
            .as_ref()
            .and_then(|seed| seed.query_at(local_time))
            .filter(|_| time_route_online);
        if time_at.is_none() && requests.retire_aiding() {
            // A qualified local reference can retire an in-flight time query
            // while cache admission is busy. Its spent dial still counts if
            // that reference later expires before receiver admission.
            if let Some(seed) = aiding.as_mut() {
                seed.unavailable(Instant::now());
            }
        }
        match requests.service_phone(
            tls,
            radio.as_ref().and_then(radio::Output::authenticated_peer),
            phone_tile,
            time_at,
            Instant::now(),
            radio.as_mut().filter(|_| phone_can_open).map(|output| {
                let next_radio = &mut next_radio;
                move |endpoint: Endpoint| {
                    let stream = output.open_relay(endpoint.address)?;
                    *next_radio = now;
                    Ok(stream)
                }
            }),
        ) {
            Some(Reply::TimeStarted) => {
                if let Some(seed) = aiding.as_mut() {
                    seed.source_started(
                        config.relays.phone_time
                            || aiding_route.is_some_and(|route| route.route() == Route::Cellular),
                    );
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
            Some(Reply::Aiding(downloaded)) => {
                if let Some(seed) = aiding.as_mut() {
                    seed.offer(downloaded, Instant::now());
                }
            }
            Some(Reply::AidingUnavailable) => {
                if let Some(seed) = aiding.as_mut() {
                    seed.unavailable(Instant::now());
                }
            }
            _ => {}
        }
        if requests.phone_request() != phone_request {
            next_radio = now;
        }
        // Ordinary summaries, export and map work take their turn first.
        // Read once only after a destination admits a complete chunk into its
        // existing frame storage. Prefer negotiated BLE; otherwise use the
        // authenticated collector. An empty read cannot cause a second drain.
        let mut collector_log_admitted = false;
        if let Some(logs) = logs.as_mut() {
            if let Err(error) = logs.service(|now, sequence, source| {
                let mut read = false;
                if let Some(output) = radio.as_mut().filter(|_| !summaries.due(now, false)) {
                    if output.offer_syslog(capture, now, sequence, |bytes| {
                        read = true;
                        source.read(bytes)
                    })? {
                        next_radio = now;
                        return Ok(true);
                    }
                }
                if !read {
                    if let Some(output) = collector.as_mut() {
                        collector_log_admitted =
                            output.offer_syslog(now, sequence, |bytes| source.read(bytes))?;
                        return Ok(collector_log_admitted);
                    }
                }
                Ok(false)
            }) {
                break Err(error.into());
            }
        }
        if collector_log_admitted {
            continue;
        }
        if let Some(output) = collector.as_mut() {
            match output.offer_capture(capture, Instant::now()) {
                Ok(true) => continue,
                Ok(false) => {}
                // Acquisition endpoints can close while a requested stop is
                // in progress. An unexpected producer loss remains a fault.
                Err(error)
                    if error.kind() == io::ErrorKind::BrokenPipe
                        && shared.lock().unwrap().stopping =>
                {
                    break Ok(());
                }
                Err(error) => break Err(error.into()),
            }
        }
        let reporting = radio.as_ref().is_some_and(radio::Output::live);
        // Backpressure must not turn an overdue summary into a busy wait.
        // Active transport work retains the bounded poll below.
        let mut wake = reporting
            .then_some(summaries.next)
            .filter(|deadline| *deadline > now);
        if let Some(deadline) = collector
            .as_ref()
            .filter(|output| output.authenticated())
            .and_then(|_| logs.as_ref().and_then(|logs| logs.next_attempt()))
        {
            wake = Some(wake.map_or(deadline, |wake| deadline.min(wake)));
        }
        if radio.is_some() {
            wake = Some(wake.map_or(next_radio, |deadline| deadline.min(next_radio)));
        }
        if let Some(deadline) = resume_retry_at {
            wake = Some(wake.map_or(deadline, |wake| deadline.min(wake)));
        }
        if capture.retirement_pending() {
            let poll = Instant::now() + ACTIVE_POLL;
            wake = Some(wake.map_or(poll, |deadline| deadline.min(poll)));
        }
        if let Some(deadline) = collector.as_ref().and_then(|output| {
            output.next_service(
                summary_route,
                archive_admitted,
                Instant::now() + ACTIVE_POLL,
            )
        }) {
            wake = Some(wake.map_or(deadline, |wake| deadline.min(wake)));
        }
        if let Some(deadline) = ip.next_service() {
            wake = Some(wake.map_or(deadline, |wake| wake.min(deadline)));
        }
        if let Some(deadline) = requests.next_service(
            Instant::now() + ACTIVE_POLL,
            radio.as_ref().is_some_and(radio::Output::live),
            aiding
                .as_ref()
                .and_then(|seed| seed.query_at(local_time))
                .filter(|_| time_route_online && (!config.relays.phone_time || phone_can_open)),
        ) {
            wake = Some(wake.map_or(deadline, |wake| wake.min(deadline)));
        }
        if let Some(deadline) = aiding
            .as_ref()
            .and_then(|seed| seed.next_service(Instant::now() + ACTIVE_POLL, local_time))
        {
            wake = Some(wake.map_or(deadline, |wake| wake.min(deadline)));
        }
        // Recheck terminal capture state before sleeping. A later transition
        // can leave an unpark token. Active work and pending retirement retain
        // their deadlines when the wake adapter is contended.
        if capture.take_ready() {
            next_radio = Instant::now();
            continue;
        }
        match wake {
            Some(deadline) => {
                thread::park_timeout(deadline.saturating_duration_since(Instant::now()))
            }
            None => thread::park(),
        }
    };
    capture.finish();
    if config.retire_radio
        || config
            .update
            .as_ref()
            .is_some_and(firmware_update::Upload::ready)
    {
        if let Some(output) = radio.as_mut() {
            output
                .shutdown(Instant::now() + Duration::from_secs(5))
                .map_err(Error::Pairing)?;
        }
    }
    result
}

/// Tracker sends at most one ordinary BLE summary per second. A changed map
/// request may advertise immediately; an accepted advertisement also spends the
/// next summary interval. Faults may report sooner than a slow configured
/// interval, while respecting the one-second floor. Backpressure never spends
/// the allowance.
struct Summaries {
    interval: Duration,
    next: Instant,
    earliest: Instant,
}

impl Summaries {
    fn new(interval: Duration, now: Instant) -> Self {
        Self {
            interval: interval.max(Duration::from_secs(1)),
            next: now,
            earliest: now,
        }
    }

    fn due(&self, now: Instant, advertise_tile: bool) -> bool {
        now >= self.next || advertise_tile
    }

    fn accepted(&mut self, now: Instant) {
        self.next = now + self.interval;
        self.earliest = now + Duration::from_secs(1);
    }

    fn sensor_failed(&mut self) {
        self.next = self.next.min(self.earliest);
    }
}
