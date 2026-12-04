//! Motion Tracker's communications workflow and endpoint ownership.
//! The product coordinates BLE, cellular summaries and map routing on one worker.
mod aiding;
mod remote;
#[cfg(test)]
mod tests;
mod uplink;

use aiding::Aiding;
pub(super) use aiding::Config as AidingConfig;
use ble::{peripheral::Service, Uuid};
use maps::wire::Response;
use maps::{Key, Tile};
use navigation::observations::ObservationReader;
use remote::Reply;
pub(super) use remote::{Relays, DIRECT_RELAY_AVAILABLE};
use std::cell::OnceCell;
use std::io;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use telemetry::{
    radio, BleServices, BleStatus, BleView, Capture, CaptureBudget, CaptureConfig, CaptureView,
    Endpoint, Snapshot,
};
pub use uplink::{Collector, Config as CellularConfig};

const ACTIVE_POLL: Duration = Duration::from_millis(15);
const MAX_REPORT_INTERVAL: Duration = Duration::from_secs(86_400);

pub fn config(
    pair_on_start: bool,
    allow_ble: bool,
    cellular: Option<CellularConfig>,
    relays: Relays,
) -> Config {
    let service = |base| Service {
        uuid: uuid(base),
        ingress: uuid(base + 1),
        egress: uuid(base + 2),
    };
    Config {
        ble: BleServices {
            pairing: service(0),
            telemetry: service(0x20),
        },
        pair_on_start,
        allow_ble,
        cellular,
        relays,
        names: Names {
            product: "motion-tracker",
            worker: "tracker-links",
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
    reserve_export: bool,
) -> CaptureConfig {
    CaptureConfig {
        scales,
        imu_rates_millihz,
        // The selected product profiles configure a 500 ms navigation period.
        // This is a product assumption, not a rate discovered by the GNSS HAL.
        gnss_rate_millihz: 2_000,
        reserve_export,
        budget: CaptureBudget {
            max_requested_bytes: 22 * 1024,
            stall_ms: 2_000,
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
    allow_ble: bool,
    pub cellular: Option<CellularConfig>,
    pub relays: Relays,
    pub names: Names,
}

pub enum Pairing {
    Start,
    Cancel,
}

#[derive(Default)]
struct Shared {
    stopping: bool,
    pairing: Option<Pairing>,
    view: BleView,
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
    pub interval: Duration,
    logs: crate::diagnostics::Logs,
    // The GNSS session outlives a joined communications restart. Keep its
    // request client and spent source budget with the moved telemetry owner.
    aiding: Option<Aiding>,
}

impl Telemetry {
    pub fn new(
        readings: ObservationReader<2>,
        capture: Capture,
        interval: Duration,
        logs: crate::diagnostics::Logs,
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
            interval,
            logs,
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
        }
        self.shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .telemetry = self.telemetry.take();
    }
}

pub struct Communications {
    shared: Arc<Mutex<Shared>>,
    task: Option<JoinHandle<io::Result<()>>>,
}

impl Communications {
    pub fn start(
        config: Config,
        telemetry: &mut Option<Telemetry>,
        mut notify: impl FnMut() + Send + 'static,
    ) -> io::Result<Self> {
        if let Some(telemetry) = telemetry.as_ref() {
            validate_interval(telemetry.interval, "telemetry report interval")?;
        }
        if let Some(collector) = config.cellular.as_ref().and_then(|config| config.collector) {
            validate_interval(collector.interval, "collector report interval")?;
        }
        Self::start_owner(telemetry, move |incoming| {
            thread::Builder::new()
                .name(config.names.worker.into())
                .stack_size(23 * 1024)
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
                        incoming.lock().unwrap().view = unavailable();
                        notify();
                        log::error!("{product} communications stopped: {error}");
                    }
                    result
                })
        })
    }

    fn start_owner(
        telemetry: &mut Option<Telemetry>,
        spawn: impl FnOnce(Arc<Mutex<Shared>>) -> io::Result<JoinHandle<io::Result<()>>>,
    ) -> io::Result<Self> {
        let owned = telemetry.take().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "communications reader is in use",
            )
        })?;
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
                Err(error)
            }
        }
    }

    /// Deliver the pairing request to the current worker, or join an exited
    /// worker and give its telemetry endpoints to the replacement.
    pub fn pair_or_start(
        links: &mut Option<Self>,
        telemetry: &mut Option<Telemetry>,
        start: impl FnOnce(&mut Option<Telemetry>) -> io::Result<Self>,
    ) -> io::Result<()> {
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

    pub fn view(&self, previous: BleView) -> BleView {
        if self.task.as_ref().is_none_or(JoinHandle::is_finished) {
            return unavailable();
        }
        self.shared
            .try_lock()
            .map_or(previous, |shared| shared.view)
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

    pub fn stop(&mut self) -> io::Result<()> {
        if let Some(task) = self.task.take() {
            self.shared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .stopping = true;
            task.thread().unpark();
            return task
                .join()
                .map_err(|_| io::Error::other("telemetry links task panicked"))?;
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

fn validate_interval(interval: Duration, name: &str) -> io::Result<()> {
    if interval.is_zero()
        || interval > MAX_REPORT_INTERVAL
        || Instant::now().checked_add(interval).is_none()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{name} must be greater than zero and at most one day"),
        ));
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

fn tls_identity(slot: &OnceCell<tls::Identity>, connections: usize) -> io::Result<&tls::Identity> {
    if slot.get().is_none() {
        let mut identity = tls::open().map_err(|error| match error {
            tls::Error::Capacity => io::ErrorKind::OutOfMemory.into(),
            error => io::Error::other(format!("TLS: {error:?}")),
        })?;
        identity
            .reserve_connection_buffers(connections)
            .map_err(|_| io::ErrorKind::OutOfMemory)?;
        let _ = slot.set(identity);
    }
    Ok(slot.get().unwrap())
}

fn run(
    shared: &Mutex<Shared>,
    mut config: Config,
    telemetry: &mut Telemetry,
    notify: &mut impl FnMut(),
) -> io::Result<()> {
    // Pairing from the display can spawn this worker after the display has
    // taken its fixed background priority.
    match execution::configure_current(execution::Priority::Normal) {
        Ok(()) | Err(execution::Error::Unsupported) => {}
        Err(error) => {
            return Err(io::Error::other(format!(
                "telemetry links priority: {error:?}"
            )))
        }
    }
    telemetry.capture.register_owner();
    let metered = config.cellular.is_some();
    let collector = config.cellular.as_ref().and_then(|config| config.collector);
    let mut modem =
        config
            .cellular
            .take()
            .and_then(|cellular| match uplink::Modem::start(cellular) {
                Ok(modem) => Some(modem),
                Err(error) => {
                    log::warn!("{} cellular disabled: {error}", config.names.product);
                    None
                }
            });
    // A failed requested modem does not admit an ambient IP fallback.
    if metered && modem.is_none() {
        config.relays = Relays::default();
    }
    let result = serve(
        shared,
        &config,
        modem.as_ref().map(|modem| (modem, collector)),
        telemetry,
        notify,
    );
    // Both transports and their shared TLS identity have left scope.
    let stopped = modem.as_mut().map_or(Ok(()), uplink::Modem::stop);
    result.and(stopped)
}

fn serve(
    shared: &Mutex<Shared>,
    config: &Config,
    modem: Option<(&uplink::Modem, Option<Collector>)>,
    telemetry: &mut Telemetry,
    notify: &mut impl FnMut(),
) -> io::Result<()> {
    let identity = OnceCell::new();
    let capture_view = telemetry.capture.view();
    let capture = &mut telemetry.capture;
    let mut summaries = Summaries::new(telemetry.interval, Instant::now());
    let readings = &mut telemetry.readings;
    let logs = &mut telemetry.logs;
    let mut snapshot = |now| Telemetry::snapshot_from(readings, &capture_view, now);
    let mut radio: Option<radio::Output<'_, _>> = None;
    let aiding = &mut telemetry.aiding;
    if let Some(seed) = aiding.as_mut() {
        seed.source_restarted(Instant::now());
    }
    let mut requests = remote::Requests::new(config.relays, Instant::now(), config.names.product);
    let mut next_radio = Instant::now();
    let mut link_generation = 0;
    let mut pairing_failed = false;
    let mut command = config.pair_on_start.then_some(Pairing::Start);
    let mut cellular = modem
        .and_then(|(_, collector)| collector)
        .map(|collector| uplink::Output::new(collector, Instant::now(), config.names.product));
    // The relay shares one connection for maps and GNSS. A display can
    // start pairing while the collector or relay is already active.
    let connections = usize::from(config.allow_ble)
        + usize::from(cellular.is_some())
        + usize::from(config.relays.map.is_some() || config.relays.time.is_some());
    let tls = || tls_identity(&identity, connections);
    let mut cellular_status = None;
    let mut reported_failure = false;

    let result = loop {
        let (pair, tile, local_time) = {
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
        let ingress = modem.is_some_and(|(modem, _)| modem.take_ingress());
        let link = modem.map(|(modem, _)| modem.state());
        let link_changed = link.is_some_and(|link| {
            let changed = link.generation != link_generation;
            link_generation = link.generation;
            changed
        });
        let ip_route_online = match link {
            Some(link) => {
                let online = matches!(link.status, cellular::Status::Online { .. });
                if !config.relays.phone_time
                    && (link_changed || !online)
                    && requests.retire_aiding()
                {
                    if let Some(seed) = aiding.as_mut() {
                        seed.unavailable(now);
                    }
                }
                online
            }
            None => DIRECT_RELAY_AVAILABLE,
        };
        if let Some(link) = link {
            let status = link.status;
            if cellular_status != Some(status) {
                log::info!("{} cellular {status:?}", config.names.product);
                cellular_status = Some(status);
            }
        }
        if radio.as_ref().is_some_and(|output| output.expired(now)) {
            capture.finish();
            radio = None;
        }
        if let Some(pair) = pair {
            pairing_failed = false;
            next_radio = now;
            match pair {
                Pairing::Cancel => {
                    capture.finish();
                    radio = None;
                }
                Pairing::Start => match radio.as_mut() {
                    Some(output) => output.show_pairing_code(),
                    None => {
                        match tls().and_then(|identity| {
                            radio::pair(identity, config.ble, config.names.product)
                        }) {
                            Ok(output) => radio = Some(output),
                            Err(error) => {
                                log::warn!("{} pairing: {error}", config.names.product);
                                pairing_failed = true;
                            }
                        }
                    }
                },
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
        let mut phone_tile = None;
        let view = match radio.as_mut() {
            Some(output) => {
                let capture_changed = capture.take_ready();
                if output.take_ready() || capture_changed || now >= next_radio {
                    phone_tile = output.service(capture, now, requests.phone_request());
                    next_radio = output.next_service(now, now + ACTIVE_POLL);
                }
                if output.live()
                    && summaries.due(
                        now,
                        output.needs_tile_advertisement(requests.phone_request()),
                    )
                    && output.offer(|| snapshot(now))
                {
                    summaries.accepted(now);
                }
                output.view()
            }
            None if pairing_failed => unavailable(),
            None => BleView::default(),
        };
        let previous = std::mem::replace(&mut shared.lock().unwrap().view, view);
        if view != previous {
            notify();
        }
        if let Some((output, link)) = cellular.as_mut().zip(link) {
            output.service(link, ingress, now, tls, || snapshot(now));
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
            ip_route_online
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
            view.link == BleStatus::Connected,
            phone_tile,
            time_at,
            Instant::now(),
            radio
                .as_mut()
                .filter(|_| phone_can_open)
                .map(|output| move |endpoint: Endpoint| output.open_relay(endpoint.address)),
        ) {
            Some(Reply::TimeStarted) => {
                if let Some(seed) = aiding.as_mut() {
                    seed.source_started(config.relays.phone_time || modem.is_some());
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
        // Ordinary summaries, export and map work take their turn first.
        // Read once only after a destination admits a complete chunk into its
        // existing frame storage. Prefer negotiated BLE; otherwise use the
        // authenticated collector. An empty read cannot cause a second drain.
        let mut collector_log_admitted = false;
        if let Err(error) = logs.service(|now, sequence, source| {
            let mut read = false;
            if let Some(output) = radio.as_mut().filter(|_| !summaries.due(now, false)) {
                if output.offer_syslog(now, sequence, |bytes| {
                    read = true;
                    source.read(bytes)
                })? {
                    return Ok(true);
                }
            }
            if !read {
                if let Some(output) = cellular.as_mut() {
                    collector_log_admitted =
                        output.offer_syslog(now, sequence, |bytes| source.read(bytes))?;
                    return Ok(collector_log_admitted);
                }
            }
            Ok(false)
        }) {
            break Err(error);
        }
        if collector_log_admitted {
            continue;
        }
        let reporting = radio.as_ref().is_some_and(radio::Output::live);
        // Backpressure must not turn an overdue summary into a busy wait.
        // Active transport work retains the bounded poll below.
        let mut wake = reporting
            .then_some(summaries.next)
            .filter(|deadline| *deadline > now);
        if let Some(deadline) = cellular
            .as_ref()
            .filter(|output| output.authenticated())
            .and_then(|_| logs.next_attempt())
        {
            wake = Some(wake.map_or(deadline, |wake| deadline.min(wake)));
        }
        let active_radio = radio.as_ref().is_some_and(radio::Output::active);
        if radio.is_some() {
            wake = Some(wake.map_or(next_radio, |deadline| deadline.min(next_radio)));
        }
        if active_radio || capture.retirement_pending() {
            let poll = Instant::now() + ACTIVE_POLL;
            wake = Some(wake.map_or(poll, |deadline| deadline.min(poll)));
        }
        if let Some(deadline) = cellular
            .as_ref()
            .zip(link)
            .and_then(|(output, link)| output.next_service(link, Instant::now() + ACTIVE_POLL))
        {
            wake = Some(wake.map_or(deadline, |wake| deadline.min(wake)));
        }
        if let Some(deadline) = requests.next_service(
            Instant::now() + ACTIVE_POLL,
            view.link == BleStatus::Connected,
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
