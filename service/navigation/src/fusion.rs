//! One ordered owner for one or two independent IMU/GNSS estimators.
use std::io;
use std::sync::mpsc::{RecvTimeoutError, TrySendError};
use std::sync::OnceLock;
use std::sync::{
    atomic::{AtomicBool, AtomicU32, Ordering},
    Arc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::estimator::{Estimator, NavState, ReceiverFix};
use gnss::GnssFix;
use imu::ImuSample;
use messaging::control::Notification;
use messaging::{bounded, latest, Inbox, Sender};

// One shared numerical stack for both estimators. Unoptimized numerical
// frames require substantially more storage.
const WORKER_STACK_BYTES: usize = if cfg!(debug_assertions) {
    2 * 1024 * 1024
} else {
    60 * 1024
};

#[cfg(feature = "probe")]
mod timing {
    use crate::estimator::ReceiverFix;
    use std::time::{Duration, Instant};

    #[derive(Default)]
    struct Measurement {
        count: u64,
        total_us: u64,
        max_us: u64,
        over_15ms: u64,
        lane: usize,
        sequence: u64,
    }

    impl Measurement {
        fn record(&mut self, elapsed: Duration, lane: usize, sequence: u64) {
            let us = elapsed.as_micros().min(u128::from(u64::MAX)) as u64;
            self.count += 1;
            self.total_us = self.total_us.saturating_add(us);
            self.over_15ms += u64::from(us >= 15_000);
            if us > self.max_us {
                self.max_us = us;
                self.lane = lane;
                self.sequence = sequence;
            }
        }

        fn report(&self, operation: &str) {
            log::info!(target: "navigation::fusion",
                "timing {operation} count={} total_us={} max_us={} over_15ms={} peak_lane={} peak_sequence={}",
                self.count, self.total_us, self.max_us, self.over_15ms, self.lane, self.sequence);
        }
    }

    #[derive(Default)]
    struct DeliveryAge {
        count: u64,
        sum_us: u64,
        min_us: u64,
        max_us: u64,
        buckets: [u64; 7],
    }

    impl DeliveryAge {
        fn record(&mut self, age_us: u64) {
            if self.count == 0 || age_us < self.min_us {
                self.min_us = age_us;
            }
            self.count += 1;
            self.sum_us = self.sum_us.saturating_add(age_us);
            self.max_us = self.max_us.max(age_us);
            let bucket = [30_000, 60_000, 90_000, 120_000, 150_000, 200_000]
                .iter()
                .position(|&limit| age_us <= limit)
                .unwrap_or(6);
            self.buckets[bucket] += 1;
        }

        fn report(&self, lane: usize, measurement: &str) {
            log::info!(target: "navigation::fusion",
                "GNSS delivery lane={lane} {measurement} count={} min_us={} mean_us={} max_us={} buckets_30_60_90_120_150_200_ms={:?}",
                self.count, self.min_us, self.sum_us / self.count.max(1), self.max_us, self.buckets);
        }
    }

    #[derive(Default)]
    struct GnssDelivery {
        capture_age: DeliveryAge,
        inbox_age: DeliveryAge,
        imu_lag: DeliveryAge,
        beyond_released: u64,
    }

    #[derive(Default)]
    pub(super) struct Probe {
        imu: Measurement,
        gnss: Measurement,
        reset: Measurement,
        publish: Measurement,
        age: Measurement,
        gnss_delivery: [GnssDelivery; 2],
    }

    impl Probe {
        pub(super) fn new() -> Self {
            Self::default()
        }

        pub(super) fn start() -> Instant {
            Instant::now()
        }

        pub(super) fn imu(&mut self, start: Instant, lane: usize, sequence: u64) {
            self.imu.record(start.elapsed(), lane, sequence);
        }

        pub(super) fn gnss(&mut self, start: Instant, lane: usize) {
            self.gnss.record(start.elapsed(), lane, 0);
        }

        pub(super) fn gnss_delivery(
            &mut self,
            fix: ReceiverFix,
            latest_imu_us: Option<u64>,
            released_imu_us: Option<u64>,
            lane: usize,
        ) {
            let Some((capture_us, submitted_us)) = fix.delivery_times() else {
                return;
            };
            let delivery = &mut self.gnss_delivery[lane];
            if let Some(age) = submitted_us.checked_sub(capture_us) {
                delivery.capture_age.record(age);
            }
            if let Some(age) = gnss::monotonic_us().checked_sub(submitted_us) {
                delivery.inbox_age.record(age);
            }
            if let Some(lag) = latest_imu_us.and_then(|imu| imu.checked_sub(capture_us)) {
                delivery.imu_lag.record(lag);
            }
            delivery.beyond_released +=
                u64::from(released_imu_us.is_some_and(|released| capture_us <= released));
        }

        pub(super) fn reset(&mut self, start: Instant, lane: usize, dropped: u32) {
            self.reset.record(start.elapsed(), lane, 0);
            log::warn!(target: "navigation::fusion", "inbox overflow lane={lane} dropped={dropped}");
        }

        pub(super) fn publish(&mut self, start: Instant) {
            self.publish.record(start.elapsed(), 0, 0);
        }

        pub(super) fn age(&mut self, captured: Option<Instant>, lane: usize, sequence: u64) {
            if let Some(captured) = captured {
                self.age.record(captured.elapsed(), lane, sequence);
            }
        }

        pub(super) fn report(&self) {
            self.imu.report("imu");
            self.gnss.report("gnss");
            self.reset.report("reset");
            self.publish.report("publish");
            self.age.report("capture_age");
            for (index, delivery) in self.gnss_delivery.iter().enumerate() {
                let lane = index + 1;
                delivery.capture_age.report(lane, "capture_age_at_submit");
                delivery.inbox_age.report(lane, "inbox_age");
                delivery.imu_lag.report(lane, "latest_imu_lag");
                log::info!(target: "navigation::fusion", "GNSS delivery lane={lane} beyond_released={}", delivery.beyond_released);
            }
        }
    }
}
#[cfg(not(feature = "probe"))]
mod timing {
    use std::time::Instant;

    pub(super) struct Probe;
    pub(super) struct Stamp;
    impl Probe {
        pub(super) const fn new() -> Self {
            Self
        }

        pub(super) fn start() -> Stamp {
            Stamp
        }
        pub(super) fn imu(&mut self, _: Stamp, _: usize, _: u64) {}
        pub(super) fn gnss(&mut self, _: Stamp, _: usize) {}
        pub(super) fn reset(&mut self, _: Stamp, _: usize, _: u32) {}
        pub(super) fn publish(&mut self, _: Stamp) {}
        pub(super) fn age(&mut self, _: Option<Instant>, _: usize, _: u64) {}
        pub(super) fn report(&self) {}
    }
}

/// Independent estimates and one selected output. Shared GNSS correlates errors;
/// these solutions must not be averaged as independent observations.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FusionSnapshot {
    /// Independent estimates indexed by primary and optional secondary IMU.
    pub estimates: [Option<NavState>; 2],
    /// Freshness at publication; `selected()` also checks expiry when read later.
    pub fresh: [bool; 2],
    /// Index of the selected usable estimate, when available.
    pub selected_imu: Option<usize>,
    /// Includes transitions to/from no eligible estimate.
    pub selection_changes: u64,
    expires: [Option<Instant>; 2],
    generations: [u32; 2],
    revisions: [u32; 2],
}

impl FusionSnapshot {
    /// A complete aligned estimate, only while its input remains fresh.
    /// Read a new snapshot through the handle at the point of use so source
    /// failure, input loss and estimator resets also invalidate the result.
    pub fn selected(&self) -> Option<NavState> {
        let index = self.selected_imu?;
        (self.fresh[index] && self.expires[index].is_some_and(|end| Instant::now() < end))
            .then_some(self.estimates[index])
            .flatten()
    }

    fn position(&self) -> Option<PositionPublication> {
        let index = self.selected_imu?;
        let selected = self.selected()?;
        let solution = selected.solution?;
        let [w, x, y, z] = solution.car_to_ned_wxyz;
        // Rotate the car's forward axis into horizontal north/east. Defer
        // atan2 until a consumer actually requests the low-rate heading.
        let forward_ned = selected
            .yaw_ready
            .then_some([1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + w * z)]);
        Some(PositionPublication {
            position: SelectedPosition {
                timestamp_us: solution.timestamp_us,
                latitude_deg: solution.latitude_deg,
                longitude_deg: solution.longitude_deg,
                imu_index: index,
                forward_ned,
            },
            expires: self.expires[index]?,
            generation: self.generations[index],
            revision: self.revisions[index],
        })
    }

    fn refresh(&mut self, now: Instant, ingress: &Ingress) {
        for index in 0..2 {
            self.fresh[index] &= self.expires[index].is_some_and(|end| now < end)
                && ingress.current(index, self.generations[index], self.revisions[index]);
        }
        if self.selected_imu.is_some_and(|index| !self.fresh[index]) {
            self.selected_imu = None;
        }
    }
}

/// The selected, aligned position at its processed physical epoch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectedPosition {
    /// Estimated solution epoch on the shared monotonic clock, in microseconds.
    pub timestamp_us: u64,
    /// WGS84 latitude in decimal degrees.
    pub latitude_deg: f64,
    /// WGS84 longitude in decimal degrees.
    pub longitude_deg: f64,
    /// Zero-based IMU lane selected by the navigation owner.
    pub imu_index: usize,
    forward_ned: Option<[f32; 2]>,
}

impl SelectedPosition {
    /// Qualified forward heading, clockwise from geodetic north, in whole
    /// degrees. A nearly vertical forward axis has no horizontal heading.
    /// Called at telemetry cadence, outside the estimator's publication path.
    pub fn heading_degrees(&self) -> Option<u16> {
        let [north, east] = self.forward_ned?;
        let horizontal = north * north + east * east;
        if !horizontal.is_finite() || horizontal < 1.0e-6 {
            return None;
        }
        let degrees = east.atan2(north).to_degrees().rem_euclid(360.0);
        Some((degrees.round() as u16) % 360)
    }
}

#[derive(Clone, Copy)]
struct PositionPublication {
    position: SelectedPosition,
    expires: Instant,
    generation: u32,
    revision: u32,
}

/// Independent latest-position reader. Coalesces unread outputs and checks
/// their original freshness and source continuity at the point of use.
pub struct PositionReader {
    reader: latest::Reader<Option<PositionPublication>>,
    ingress: Arc<Ingress>,
}

impl PositionReader {
    /// Read the selected position if it remains current, fresh, and usable.
    pub fn latest(&mut self) -> Option<SelectedPosition> {
        let publication = self.reader.read()?;
        (!self.ingress.retired.load(Ordering::Acquire)
            && Instant::now() < publication.expires
            && self.ingress.current(
                publication.position.imu_index,
                publication.generation,
                publication.revision,
            ))
        .then_some(publication.position)
    }
}

#[derive(Clone, Copy, Debug)]
enum Event {
    Imu {
        index: usize,
        sample: ImuSample,
        captured: Option<Instant>,
        generation: u32,
    },
    Gnss(ReceiverFix),
    Wake,
    Shutdown,
}

#[derive(Default)]
struct Ingress {
    started: OnceLock<bool>,
    failed: [AtomicBool; 2],
    generation: [AtomicU32; 2],
    revision: [AtomicU32; 2],
    gnss_failed: AtomicBool,
    retired: AtomicBool,
}

impl Ingress {
    fn current(&self, index: usize, generation: u32, revision: u32) -> bool {
        !self.failed[index].load(Ordering::Acquire)
            && generation == self.generation[index].load(Ordering::Acquire)
            && revision == self.revision[index].load(Ordering::Acquire)
    }
}

// Startup runs on the numerical worker; failure and host unwind both
// release the caller's one-time wait without a data queue.
struct Starting(Arc<Ingress>);
impl Drop for Starting {
    fn drop(&mut self) {
        if self.0.started.get().is_none() {
            let _ = self.0.started.set(false);
        }
    }
}

/// Source-owned bounded fusion input for one IMU lane.
#[derive(Clone)]
pub struct ImuInput {
    sender: Sender<Event>,
    ingress: Arc<Ingress>,
    index: usize,
    enabled: bool,
}

/// Source-owned bounded input for shared GNSS observations.
#[derive(Clone)]
pub struct GnssInput {
    sender: Sender<Event>,
    ingress: Arc<Ingress>,
}

/// Admission result of one measurement into the fusion inbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submit {
    /// The measurement was admitted.
    Accepted,
    /// The bounded inbox was full and the measurement was dropped.
    Dropped,
    /// The receiving fusion owner was disconnected.
    Disconnected,
    /// The corresponding estimator lane is disabled.
    Disabled,
}

impl ImuInput {
    /// A sensor callback can submit directly to this consumer. Admission and
    /// terminal state are owned by the navigation input.
    pub fn accept(&self, event: imu::Event) -> messaging::DeliveryResult<imu::Event> {
        let result = match event {
            imu::Event::Sample(sample) => self.submit(sample),
            imu::Event::Temperature(_) => return Ok(()),
            imu::Event::Failed(_) => {
                self.fail();
                return Ok(());
            }
        };
        match result {
            Submit::Accepted | Submit::Disabled => Ok(()),
            Submit::Dropped => Err(messaging::Rejected {
                value: event,
                error: messaging::DeliveryError::Full,
            }),
            Submit::Disconnected => Err(messaging::Rejected {
                value: event,
                error: messaging::DeliveryError::Closed,
            }),
        }
    }
    /// Nonblocking raw input admission. Offer every acquired physical interval.
    /// Inbox loss is retained independently and invalidates this estimator's history.
    pub fn submit(&self, sample: ImuSample) -> Submit {
        if !self.enabled {
            return Submit::Disabled;
        }
        if self.ingress.failed[self.index].load(Ordering::Acquire) {
            return Submit::Disconnected;
        }
        let result = submit(
            &self.sender,
            Event::Imu {
                index: self.index,
                sample,
                captured: sample
                    .local_instant()
                    .and_then(|(at, uncertainty)| at.checked_sub(uncertainty)),
                generation: self.ingress.generation[self.index].load(Ordering::Acquire),
            },
        );
        if result == Submit::Dropped {
            self.ingress.generation[self.index].fetch_add(1, Ordering::AcqRel);
        }
        result
    }

    /// Terminal acquisition failure survives a full data inbox. A replacement
    /// acquisition requires a fresh service lifetime.
    pub fn fail(&self) {
        if !self.ingress.failed[self.index].swap(true, Ordering::AcqRel) {
            let _ = self.sender.try_send(Event::Wake);
        }
    }
}

impl GnssInput {
    // Preserve the original rejected value without allocating.
    /// Translate an incoming GNSS event into fusion input or retained source failure.
    #[allow(clippy::result_large_err)]
    pub fn accept(&self, event: gnss::Event) -> messaging::DeliveryResult<gnss::Event> {
        let result = match event {
            gnss::Event::Fix(fix) => self.submit(fix),
            gnss::Event::Failed(_) => {
                self.fail();
                return Ok(());
            }
            _ => return Ok(()),
        };
        match result {
            Submit::Accepted | Submit::Disabled => Ok(()),
            Submit::Dropped => Err(messaging::Rejected {
                value: event,
                error: messaging::DeliveryError::Full,
            }),
            Submit::Disconnected => Err(messaging::Rejected {
                value: event,
                error: messaging::DeliveryError::Closed,
            }),
        }
    }
    /// Offer each receiver epoch once; the worker feeds both estimators.
    pub fn submit(&self, fix: GnssFix) -> Submit {
        if self.ingress.gnss_failed.load(Ordering::Acquire) {
            return Submit::Disconnected;
        }
        submit(&self.sender, Event::Gnss(fix.into()))
    }

    /// GNSS loss leaves IMU navigation dead reckoning under its health limits.
    pub fn fail(&self) {
        if !self.ingress.gnss_failed.swap(true, Ordering::AcqRel) {
            let _ = self.sender.try_send(Event::Wake);
        }
    }
}

fn submit(sender: &Sender<Event>, event: Event) -> Submit {
    match sender.try_send(event) {
        Ok(()) => Submit::Accepted,
        Err(TrySendError::Full(_)) => Submit::Dropped,
        Err(TrySendError::Disconnected(_)) => Submit::Disconnected,
    }
}

/// Source-specific producer endpoints for the fusion owner.
#[derive(Clone)]
pub struct FusionInputs {
    /// Primary IMU input.
    pub imu: ImuInput,
    /// Secondary IMU input; disabled if no secondary estimator was configured.
    pub secondary_imu: ImuInput,
    /// Shared GNSS input.
    pub gnss: GnssInput,
}

impl FusionInputs {
    /// Return the IMU producer at the selected lane index, if present.
    pub fn imu(&self, index: usize) -> Option<&ImuInput> {
        [&self.imu, &self.secondary_imu]
            .get(index)
            .copied()
            .filter(|input| input.enabled)
    }
}

/// Fusion inbox, estimator and publication settings.
#[derive(Clone, Copy, Debug)]
pub struct FusionConfig {
    /// Bounded measurement and control inbox capacity.
    pub inbox_capacity: usize,
    /// Publication cadence only; every raw input still reaches the estimator.
    pub publish_every_imu: u8,
    /// Primary estimator configuration.
    pub primary: sensor_fusion::Config,
    /// Optional independent configuration for the secondary IMU estimator.
    pub secondary: Option<sensor_fusion::Config>,
    /// Maximum age of a published estimate before it becomes stale.
    pub fresh_for: Duration,
}

impl Default for FusionConfig {
    fn default() -> Self {
        Self {
            // About 0.3 s of two 100 Hz streams, excluding source FIFO bursts.
            // Overload invalidates continuity; it never extends a measured interval.
            inbox_capacity: 64,
            publish_every_imu: 10,
            primary: sensor_fusion::Config::default(),
            secondary: None,
            fresh_for: Duration::from_millis(500),
        }
    }
}

/// Owns the fusion input inbox, configuration and output publishers before startup.
pub struct FusionService {
    config: FusionConfig,
    inbox: Inbox<Event>,
    control: Sender<Event>,
    ingress: Arc<Ingress>,
    output: latest::Publisher<Option<FusionSnapshot>, 1>,
    reader: Option<latest::Reader<Option<FusionSnapshot>>>,
    position: Option<latest::Publisher<Option<PositionPublication>, 1>>,
}

/// Counters for fusion worker progress and continuity recovery.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FusionStats {
    /// Number of processed input events.
    pub inputs: u64,
    /// Number of output publications.
    pub outputs: u64,
    /// Handled overflow notices, not the number of missing physical samples.
    pub continuity_resets: u64,
}

/// Running fusion owner with output reader and explicit retirement control.
pub struct FusionHandle {
    control: Sender<Event>,
    ingress: Arc<Ingress>,
    reader: latest::Reader<Option<FusionSnapshot>>,
    join: Option<JoinHandle<FusionStats>>,
    stopping: Arc<AtomicBool>,
}

impl FusionService {
    /// Create a fusion owner and its source endpoints using default settings.
    pub fn new() -> (Self, FusionInputs) {
        Self::with_config(FusionConfig::default())
    }

    /// Create a fusion owner and bounded source endpoints using the supplied settings.
    pub fn with_config(config: FusionConfig) -> (Self, FusionInputs) {
        assert!(
            config.inbox_capacity > 0,
            "fusion inbox capacity must be nonzero"
        );
        assert!(
            config.publish_every_imu > 0,
            "fusion publish cadence must be nonzero"
        );
        assert!(
            !config.fresh_for.is_zero(),
            "fusion freshness must be nonzero"
        );
        let (sender, inbox) = bounded(config.inbox_capacity);
        let (output, [reader]) = latest::empty();
        let ingress = Arc::new(Ingress::default());
        let inputs = FusionInputs {
            imu: ImuInput {
                sender: sender.clone(),
                ingress: ingress.clone(),
                index: 0,
                enabled: true,
            },
            secondary_imu: ImuInput {
                sender: sender.clone(),
                ingress: ingress.clone(),
                index: 1,
                enabled: config.secondary.is_some(),
            },
            gnss: GnssInput {
                sender: sender.clone(),
                ingress: ingress.clone(),
            },
        };
        (
            Self {
                config,
                inbox,
                control: sender,
                ingress,
                output,
                reader: Some(reader),
                position: None,
            },
            inputs,
        )
    }

    /// Reserve one compact position reader before starting the worker. The
    /// reader has its own fixed buffers; diagnostics retain their own snapshot.
    /// A second request returns None without allocating another endpoint.
    pub fn position_reader(&mut self) -> Option<PositionReader> {
        if self.position.is_some() {
            return None;
        }
        let (publisher, [reader]) = latest::empty();
        self.position = Some(publisher);
        Some(PositionReader {
            reader,
            ingress: self.ingress.clone(),
        })
    }

    /// Start the fusion worker with its reserved execution stack and return the running handle.
    pub fn start(self) -> io::Result<FusionHandle> {
        self.start_with_wake(|| {})
    }

    /// Notify after output admission and retirement. Startup validates on the
    /// numerical worker, avoiding large constructors on the caller's display stack.
    pub fn start_with_wake(
        mut self,
        wake: impl FnMut() + Send + 'static,
    ) -> io::Result<FusionHandle> {
        let reader = self.reader.take().expect("owned fusion reader");
        let control = self.control.clone();
        let ingress = self.ingress.clone();
        let stopping = Arc::new(AtomicBool::new(false));
        let stop = stopping.clone();
        let join = thread::Builder::new()
            .name("fusion-service".into())
            .stack_size(WORKER_STACK_BYTES)
            .spawn(move || {
                let starting = Starting(self.ingress.clone());
                let mut output_wake = OutputWake {
                    ingress: self.ingress.clone(),
                    wake: Notification::new(wake),
                };
                let core = FusionCore::new(self.config);
                let _ = starting.0.started.set(core.is_ok());
                match core {
                    Ok(core) => run(self, core, &stop, &mut output_wake.wake),
                    Err(_) => FusionStats::default(),
                }
            })?;
        let handle = FusionHandle {
            control,
            ingress,
            reader,
            join: Some(join),
            stopping,
        };
        if *handle.ingress.started.wait() {
            Ok(handle)
        } else {
            handle.stop()?;
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid fusion configuration",
            ))
        }
    }
}

impl FusionHandle {
    /// Read the current estimate at the point of use, even without a new
    /// publication. Checks capture age, input loss, and worker retirement.
    pub fn latest(&mut self) -> io::Result<Option<FusionSnapshot>> {
        let snapshot = self.reader.read();
        self.validate(snapshot)
    }

    /// Read a new publication, coalescing intermediate estimates. Inspect this
    /// after a wake from [`FusionService::start_with_wake`].
    pub fn try_latest(&mut self) -> io::Result<Option<FusionSnapshot>> {
        let snapshot = self.reader.try_read().flatten();
        self.validate(snapshot)
    }

    fn validate(&self, mut snapshot: Option<FusionSnapshot>) -> io::Result<Option<FusionSnapshot>> {
        if self.ingress.retired.load(Ordering::Acquire) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if let Some(snapshot) = &mut snapshot {
            snapshot.refresh(Instant::now(), &self.ingress);
        }
        Ok(snapshot)
    }

    /// Join after acquisition stops; admitted inputs precede the shutdown marker.
    pub fn stop(mut self) -> io::Result<FusionStats> {
        let _ = self.control.send(Event::Shutdown);
        self.join
            .take()
            .expect("owned join")
            .join()
            .map_err(|_| io::Error::other("fusion service panicked"))
    }
    fn request_stop(&self) {
        self.stopping.store(true, Ordering::Release);
        let _ = self.control.try_send(Event::Shutdown);
    }
}
impl Drop for FusionHandle {
    fn drop(&mut self) {
        self.request_stop();
    }
}

struct OutputWake<W: FnMut()> {
    ingress: Arc<Ingress>,
    wake: Notification<W>,
}
impl<W: FnMut()> Drop for OutputWake<W> {
    fn drop(&mut self) {
        self.ingress.retired.store(true, Ordering::Release);
        self.wake.retire();
    }
}

struct Lane {
    estimator: Box<Estimator>,
    captured: Option<Instant>,
    capture_us: Option<u64>,
    failed: bool,
    since_output: u8,
    generation: u32,
}

impl Lane {
    fn expires(&self, fresh_for: Duration) -> Option<Instant> {
        let captured = self.captured?;
        let source_end = captured.checked_add(fresh_for)?;
        match self.estimator.timestamp_us() {
            Some(timestamp_us) => {
                let lag = Duration::from_micros(self.capture_us?.checked_sub(timestamp_us)?);
                let solution_end = captured
                    .checked_sub(lag)?
                    .checked_add(Duration::from_micros(self.estimator.holdback_us()))?
                    .checked_add(fresh_for)?;
                Some(source_end.min(solution_end))
            }
            None => Some(source_end),
        }
    }
}

struct FusionCore {
    lanes: [Option<Lane>; 2],
    selected: Option<usize>,
    selection_changes: u64,
    fresh_for: Duration,
}

impl FusionCore {
    fn new(config: FusionConfig) -> Result<Self, sensor_fusion::RuntimeError> {
        #[allow(
            clippy::question_mark,
            reason = "The explicit match avoids another estimator-sized optimized stack temporary."
        )]
        fn lane(config: sensor_fusion::Config) -> Result<Lane, sensor_fusion::RuntimeError> {
            // Matching directly lets optimized code box the large success value
            // without another estimator-sized temporary from `?`.
            let estimator = match Estimator::new(config) {
                Ok(estimator) => Box::new(estimator),
                Err(error) => return Err(error),
            };
            Ok(Lane {
                estimator,
                captured: None,
                capture_us: None,
                failed: false,
                since_output: 0,
                generation: 0,
            })
        }
        Ok(Self {
            lanes: [
                Some(lane(config.primary)?),
                config.secondary.map(lane).transpose()?,
            ],
            selected: None,
            selection_changes: 0,
            fresh_for: config.fresh_for,
        })
    }

    fn reconcile(
        &mut self,
        ingress: &Ingress,
        stats: &mut FusionStats,
        probe: &mut timing::Probe,
    ) -> bool {
        let mut changed = false;
        for (index, lane) in self.lanes.iter_mut().enumerate() {
            let Some(lane) = lane else { continue };
            if ingress.failed[index].load(Ordering::Acquire) && !lane.failed {
                lane.failed = true;
                lane.estimator.fail();
                ingress.revision[index].store(lane.estimator.revision(), Ordering::Release);
                lane.captured = None;
                changed = true;
            }
            let generation = ingress.generation[index].load(Ordering::Acquire);
            if generation != lane.generation && !lane.failed {
                let dropped = generation.wrapping_sub(lane.generation);
                lane.generation = generation;
                let began = timing::Probe::start();
                lane.estimator.reset();
                probe.reset(began, index + 1, dropped);
                ingress.revision[index].store(lane.estimator.revision(), Ordering::Release);
                lane.captured = None;
                lane.capture_us = None;
                stats.continuity_resets = stats.continuity_resets.saturating_add(1);
                changed = true;
            }
        }
        changed
    }

    fn deadline(&self, now: Instant) -> Option<Instant> {
        self.lanes
            .iter()
            .flatten()
            .filter_map(|lane| lane.expires(self.fresh_for))
            .filter(|end| *end > now)
            .min()
    }

    fn snapshot(&mut self, now: Instant) -> FusionSnapshot {
        let estimates =
            std::array::from_fn(|i| self.lanes[i].as_ref().map(|lane| lane.estimator.snapshot()));
        let expires = std::array::from_fn(|i| self.lanes[i].as_ref()?.expires(self.fresh_for));
        let fresh = std::array::from_fn(|i| {
            self.lanes[i]
                .as_ref()
                .is_some_and(|lane| !lane.failed && expires[i].is_some_and(|end| now < end))
        });
        let selected = select(self.selected, &estimates, fresh);
        if selected != self.selected {
            self.selection_changes = self.selection_changes.saturating_add(1);
            self.selected = selected;
        }
        FusionSnapshot {
            estimates,
            fresh,
            selected_imu: selected,
            selection_changes: self.selection_changes,
            expires,
            generations: std::array::from_fn(|i| {
                self.lanes[i].as_ref().map_or(0, |lane| lane.generation)
            }),
            revisions: std::array::from_fn(|i| {
                self.lanes[i]
                    .as_ref()
                    .map_or(0, |lane| lane.estimator.revision())
            }),
        }
    }
}

fn select(
    current: Option<usize>,
    estimates: &[Option<NavState>; 2],
    fresh: [bool; 2],
) -> Option<usize> {
    let eligible = |i: usize| {
        fresh[i]
            && estimates[i].as_ref().is_some_and(|state| {
                state.navigation_usable
                    && state.tilt_ready
                    && state.yaw_ready
                    && state.solution.is_some()
            })
    };
    current
        .filter(|i| eligible(*i))
        .or_else(|| (0..2).find(|i| eligible(*i)))
}

fn run(
    mut service: FusionService,
    mut core: FusionCore,
    stopping: &AtomicBool,
    wake: &mut Notification<impl FnMut()>,
) -> FusionStats {
    let mut stats = FusionStats::default();
    let mut probe = timing::Probe::new();
    while !stopping.load(Ordering::Acquire) {
        let now = Instant::now();
        let timeout = core
            .deadline(now)
            .map(|end| end.saturating_duration_since(now));
        let event = match service.inbox.wait(timeout) {
            Ok(Event::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(event) => Some(event),
            Err(RecvTimeoutError::Timeout) => None,
        };
        let mut publish =
            core.reconcile(&service.ingress, &mut stats, &mut probe) || event.is_none();
        match event {
            Some(Event::Imu {
                index,
                sample,
                captured,
                generation,
            }) => {
                stats.inputs = stats.inputs.saturating_add(1);
                if let Some(lane) = core.lanes[index]
                    .as_mut()
                    .filter(|lane| !lane.failed && lane.generation == generation)
                {
                    let before = lane.estimator.revision();
                    probe.age(captured, index + 1, sample.sequence);
                    let began = timing::Probe::start();
                    let admitted = lane.estimator.on_imu(sample);
                    probe.imu(began, index + 1, sample.sequence);
                    if admitted {
                        lane.captured = captured;
                        lane.capture_us = Some(sample.timestamp_us);
                    }
                    let revision = lane.estimator.revision();
                    service.ingress.revision[index].store(revision, Ordering::Release);
                    publish |= revision != before;
                    lane.since_output = lane.since_output.saturating_add(1);
                    if lane.since_output >= service.config.publish_every_imu {
                        lane.since_output = 0;
                        publish = true;
                    }
                }
            }
            Some(Event::Gnss(fix)) => {
                stats.inputs = stats.inputs.saturating_add(1);
                for (index, lane) in core.lanes.iter_mut().enumerate() {
                    if let Some(lane) = lane.as_mut().filter(|lane| !lane.failed) {
                        #[cfg(feature = "probe")]
                        probe.gnss_delivery(
                            fix,
                            lane.capture_us,
                            lane.estimator.released_imu_us(),
                            index,
                        );
                        let began = timing::Probe::start();
                        lane.estimator.on_receiver_fix(fix);
                        probe.gnss(began, index + 1);
                        service.ingress.revision[index]
                            .store(lane.estimator.revision(), Ordering::Release);
                    }
                }
                publish = true;
            }
            Some(Event::Wake) | None => {}
            Some(Event::Shutdown) => unreachable!("handled before dispatch"),
        }
        if !publish {
            continue;
        }
        let began = timing::Probe::start();
        let snapshot = core.snapshot(Instant::now());
        if let Some(position) = &mut service.position {
            position.publish(snapshot.position());
        }
        service.output.publish(Some(snapshot));
        stats.outputs = stats.outputs.saturating_add(1);
        wake.notify();
        probe.publish(began);
    }
    probe.report();
    stats
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    pub(crate) fn start(service: FusionService) -> FusionHandle {
        let caller = thread::current();
        service.start_with_wake(move || caller.unpark()).unwrap()
    }

    pub(crate) fn next(handle: &mut FusionHandle, deadline: Instant) -> FusionSnapshot {
        loop {
            if let Some(snapshot) = handle.try_latest().unwrap() {
                return snapshot;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "fusion did not publish before the deadline"
            );
            thread::park_timeout(remaining);
        }
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    #[test]
    fn a_panicking_output_wake_remains_a_joined_worker_failure() {
        let (fusion, inputs) = FusionService::with_config(FusionConfig {
            publish_every_imu: 1,
            ..FusionConfig::default()
        });
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = calls.clone();
        let handle = fusion
            .start_with_wake(move || {
                count.fetch_add(1, Ordering::SeqCst);
                panic!("output wake failed");
            })
            .unwrap();
        assert_eq!(
            inputs.imu.submit(ImuSample {
                sequence: 1,
                timestamp_us: 10_000,
                is_capture_time: true,
                sample_interval_us: 10_000,
                accel_mps2: [0.0, 0.0, -9.80665],
                gyro_rps: [0.0; 3],
            }),
            Submit::Accepted
        );
        assert_eq!(
            handle.stop().unwrap_err().to_string(),
            "fusion service panicked"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn wake_follows_latest_publication_and_worker_retirement() {
        let (fusion, inputs) = FusionService::with_config(FusionConfig {
            publish_every_imu: 1,
            ..FusionConfig::default()
        });
        let (wake, notifications) = std::sync::mpsc::sync_channel(1);
        let mut handle = fusion
            .start_with_wake(move || {
                let _ = wake.try_send(());
            })
            .unwrap();
        assert_eq!(
            inputs.imu.submit(ImuSample {
                sequence: 1,
                timestamp_us: 10_000,
                is_capture_time: true,
                sample_interval_us: 10_000,
                accel_mps2: [0.0, 0.0, -9.80665],
                gyro_rps: [0.0; 3],
            }),
            Submit::Accepted
        );
        notifications.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(
            handle.try_latest().unwrap().unwrap().estimates[0]
                .unwrap()
                .imu_sequence,
            1
        );
        handle.control.try_send(Event::Shutdown).unwrap();
        notifications.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(
            handle.latest().unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        handle.stop().unwrap();
    }

    #[test]
    fn explicit_stop_drains_previously_admitted_inputs() {
        let (fusion, inputs) = FusionService::new();
        for sequence in 1..=5 {
            assert_eq!(
                inputs.imu.submit(ImuSample {
                    sequence,
                    timestamp_us: 10_000,
                    is_capture_time: true,
                    sample_interval_us: 10_000,
                    accel_mps2: [0.0, 0.0, -9.80665],
                    gyro_rps: [0.0; 3],
                }),
                Submit::Accepted
            );
        }
        assert_eq!(fusion.start().unwrap().stop().unwrap().inputs, 5);
    }
    #[test]
    fn dropped_fusion_handle_retires_its_inbox_after_partial_app_startup() {
        let (fusion, inputs) = FusionService::new();
        let handle = fusion.start().unwrap();
        drop(handle);
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        let sample = ImuSample {
            sequence: 1,
            timestamp_us: 10_000,
            is_capture_time: true,
            sample_interval_us: 10_000,
            accel_mps2: [0.0, 0.0, -9.80665],
            gyro_rps: [0.0; 3],
        };
        while !matches!(inputs.imu.submit(sample), Submit::Disconnected) {
            assert!(std::time::Instant::now() < deadline, "fusion task leaked");
            std::thread::yield_now();
        }
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::{EstimatorIssue, Solution};

    fn sample(sequence: u64, timestamp_us: u64) -> ImuSample {
        ImuSample {
            sequence,
            timestamp_us,
            is_capture_time: true,
            sample_interval_us: 10_000,
            accel_mps2: [0.0, 0.0, -9.80665],
            gyro_rps: [0.0; 3],
        }
    }

    fn fix() -> GnssFix {
        GnssFix {
            sequence: 1,
            timestamp_us: 10_000,
            is_capture_time: true,
            receiver_utc_ms: None,
            latitude_deg: 43.0,
            longitude_deg: -79.0,
            altitude_m: Some(100.0),
            velocity_ned_mps: Some([0.0; 3]),
            speed_mps: 0.0,
            course_rad: None,
            quality: Some(gnss::FixQuality {
                satellites_used: 12,
                horizontal_accuracy_m: 2.0,
                vertical_accuracy_m: 3.0,
                speed_accuracy_mps: 0.2,
                position_dop: None,
                satellites: None,
            }),
        }
    }

    fn ready() -> NavState {
        NavState {
            solution: Some(Solution {
                timestamp_us: 10_000,
                latitude_deg: 43.0,
                longitude_deg: -79.0,
                altitude_m: 100.0,
                velocity_ned_mps: [1.0, 2.0, 3.0],
                car_to_ned_wxyz: [1.0, 0.0, 0.0, 0.0],
            }),
            navigation_usable: true,
            tilt_ready: true,
            yaw_ready: true,
            ..NavState::default()
        }
    }

    fn known_mount_profile() -> sensor_fusion::Config {
        let mut config = sensor_fusion::Config::default();
        config.initialization.mount_mode =
            sensor_fusion::MountMode::Manual(stack_algebra::robotics::Rotation::identity());
        config.initialization.prior_std.as_mut_slice()[15..18].fill(0.02);
        config.timing.buffer_latency_s = 0.1;
        config.constraints.rear_axle = false;
        config.constraints.gyro_turn = false;
        config
    }

    fn constant_velocity_imu() -> ImuSample {
        use sensor_fusion::navigation::geodetic::{self, Ned, Sensor, EARTH_RATE};
        use sensor_fusion::navigation::prediction;
        use stack_algebra::robotics::Rotation;
        let position = geodetic::geodetic_to_ecef(0.0, 0.0, 123.0).unwrap();
        let q_se = (geodetic::ned_to_ecef(0.0, 0.0).unwrap() * Rotation::<Ned, Sensor>::identity())
            .inverse();
        ImuSample {
            accel_mps2: (q_se * -prediction::gravity(position).0).into_array(),
            gyro_rps: (q_se * EARTH_RATE).into_array(),
            ..sample(0, 0)
        }
    }

    fn moving_fix(sequence: u64, timestamp_us: u64) -> GnssFix {
        GnssFix {
            sequence,
            timestamp_us,
            latitude_deg: timestamp_us as f64 * 6.0e-6 / 110_574.0,
            longitude_deg: 0.0,
            altitude_m: Some(123.0),
            velocity_ned_mps: Some([6.0, 0.0, 0.0]),
            speed_mps: 6.0,
            ..fix()
        }
    }

    #[test]
    fn selection_requires_both_alignment_criteria_and_retains_a_healthy_secondary() {
        let mut estimates = [Some(ready()), Some(ready())];
        assert_eq!(select(None, &estimates, [true, true]), Some(0));
        assert_eq!(select(Some(0), &estimates, [false, true]), Some(1));
        // Recovery of primary alone does not flap a healthy selected output.
        assert_eq!(select(Some(1), &estimates, [true, true]), Some(1));
        for (tilt, yaw) in [(false, true), (true, false)] {
            estimates[1].as_mut().unwrap().tilt_ready = tilt;
            estimates[1].as_mut().unwrap().yaw_ready = yaw;
            assert_eq!(select(Some(1), &estimates, [false, true]), None);
        }
        estimates[1] = Some(NavState {
            navigation_usable: false,
            ..ready()
        });
        assert_eq!(select(Some(1), &estimates, [false, true]), None);
    }

    #[test]
    fn retained_snapshot_expires_without_any_further_sensor_events() {
        let mut snapshot = FusionSnapshot {
            estimates: [Some(ready()), None],
            fresh: [true, false],
            selected_imu: Some(0),
            selection_changes: 1,
            expires: [Some(Instant::now()), None],
            generations: [0; 2],
            revisions: [0; 2],
        };
        assert!(snapshot.selected().is_none());
        snapshot.refresh(Instant::now(), &Ingress::default());
        assert_eq!(snapshot.selected_imu, None);
        assert_eq!(snapshot.fresh, [false, false]);
    }

    #[test]
    fn queued_output_cannot_survive_lost_input_terminal_failure_or_internal_reset() {
        for case in 0..3 {
            let ingress = Ingress::default();
            let mut snapshot = FusionSnapshot {
                estimates: [Some(ready()), None],
                fresh: [true, false],
                selected_imu: Some(0),
                selection_changes: 1,
                expires: [Some(Instant::now() + Duration::from_secs(1)), None],
                generations: [0; 2],
                revisions: [0; 2],
            };
            match case {
                0 => {
                    ingress.generation[0].store(1, Ordering::Release);
                }
                1 => {
                    ingress.failed[0].store(true, Ordering::Release);
                }
                _ => {
                    ingress.revision[0].store(1, Ordering::Release);
                }
            }
            snapshot.refresh(Instant::now(), &ingress);
            assert!(snapshot.selected().is_none());
            assert_eq!(snapshot.selected_imu, None);
        }
    }

    #[test]
    fn latest_read_invalidates_a_previous_publication_after_source_failure() {
        let (mut service, inputs) = FusionService::new();
        service.output.publish(Some(FusionSnapshot {
            estimates: [Some(ready()), None],
            fresh: [true, false],
            selected_imu: Some(0),
            selection_changes: 1,
            expires: [Some(Instant::now() + Duration::from_secs(1)), None],
            generations: [0; 2],
            revisions: [0; 2],
        }));
        let mut handle = service.start().unwrap();
        assert!(handle.latest().unwrap().unwrap().selected().is_some());
        inputs.imu.fail();
        assert!(handle.latest().unwrap().unwrap().selected().is_none());
        handle.stop().unwrap();
    }

    #[test]
    fn selected_position_reader_rejects_expired_or_invalidated_output() {
        let (mut service, _) = FusionService::new();
        let mut reader = service.position_reader().unwrap();
        assert!(service.position_reader().is_none());
        assert_eq!(reader.latest(), None);
        let mut snapshot = FusionSnapshot {
            estimates: [Some(ready()), Some(ready())],
            fresh: [true, true],
            selected_imu: Some(1),
            selection_changes: 1,
            expires: [Some(Instant::now() + Duration::from_secs(10)); 2],
            generations: [0; 2],
            revisions: [0; 2],
        };
        let publisher = service.position.as_mut().unwrap();
        publisher.publish(snapshot.position());
        assert_eq!(
            reader.latest(),
            Some(SelectedPosition {
                timestamp_us: 10_000,
                latitude_deg: 43.0,
                longitude_deg: -79.0,
                imu_index: 1,
                forward_ned: Some([1.0, 0.0]),
            })
        );
        assert_eq!(reader.latest().unwrap().heading_degrees(), Some(0));
        let mut turned = ready();
        turned.solution.as_mut().unwrap().car_to_ned_wxyz = [
            std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
        ];
        snapshot.estimates[1] = Some(turned);
        publisher.publish(snapshot.position());
        assert_eq!(reader.latest().unwrap().heading_degrees(), Some(90));
        turned.solution.as_mut().unwrap().car_to_ned_wxyz = [
            std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
            0.0,
        ];
        snapshot.estimates[1] = Some(turned);
        publisher.publish(snapshot.position());
        assert_eq!(reader.latest().unwrap().heading_degrees(), None);
        // A read never falls back to the other lane while the owner has
        // not yet published a new selection.
        service.ingress.generation[1].store(1, Ordering::Release);
        assert_eq!(reader.latest(), None);
        snapshot.generations[1] = 1;
        publisher.publish(snapshot.position());
        assert!(reader.latest().is_some());
        service.ingress.revision[1].store(1, Ordering::Release);
        assert_eq!(reader.latest(), None);
        snapshot.revisions[1] = 1;
        publisher.publish(snapshot.position());
        service.ingress.failed[1].store(true, Ordering::Release);
        assert_eq!(reader.latest(), None);
        snapshot.selected_imu = Some(0);
        publisher.publish(snapshot.position());
        assert_eq!(reader.latest().unwrap().imu_index, 0);
        let expired = PositionPublication {
            expires: Instant::now(),
            ..snapshot.position().unwrap()
        };
        publisher.publish(Some(expired));
        assert_eq!(reader.latest(), None);
        publisher.publish(snapshot.position());
        service.start().unwrap().stop().unwrap();
        assert_eq!(reader.latest(), None);
    }

    #[test]
    fn delayed_fifo_capture_does_not_renew_source_freshness() {
        let mut core = FusionCore::new(FusionConfig::default()).unwrap();
        let now = Instant::now();
        let lane = core.lanes[0].as_mut().unwrap();
        lane.estimator.on_imu(sample(1, 1_000_000));
        lane.capture_us = Some(1_000_000);
        lane.captured = Some(now - Duration::from_millis(1630));
        let snapshot = core.snapshot(now);
        assert!(!snapshot.fresh[0]);
        assert!(snapshot.selected().is_none());
    }

    #[test]
    fn pose_age_sets_an_earlier_wake_than_source_age() {
        let profile = known_mount_profile();
        let mut core = FusionCore::new(FusionConfig {
            primary: profile,
            secondary: Some(profile),
            fresh_for: Duration::from_millis(500),
            ..FusionConfig::default()
        })
        .unwrap();
        let input = constant_velocity_imu();
        let now = Instant::now();
        let lane = core.lanes[0].as_mut().unwrap();
        for sequence in 0..=30 {
            let timestamp_us = 1_000_000 + sequence * 10_000;
            if sequence % 10 == 0 {
                assert!(lane
                    .estimator
                    .on_gnss(moving_fix(sequence / 10 + 1, timestamp_us)));
            }
            assert!(lane.estimator.on_imu(ImuSample {
                sequence,
                timestamp_us,
                ..input
            }));
        }
        let pose_epoch = lane.estimator.snapshot().solution.unwrap().timestamp_us;
        assert_eq!(lane.estimator.timestamp_us(), Some(pose_epoch));
        // A recently captured input does not renew an older numerical pose.
        // A pose 400 ms behind this input, with five 10 ms retained intervals,
        // has 150 ms remaining before the 500 ms freshness limit is reached.
        lane.captured = Some(now);
        lane.capture_us = Some(pose_epoch + 400_000);
        core.lanes[1].as_mut().unwrap().captured = Some(now);
        let pose_end = now + Duration::from_millis(150);
        let source_end = now + Duration::from_millis(500);
        assert_eq!(core.deadline(now), Some(pose_end));
        assert_eq!(
            core.snapshot(pose_end - Duration::from_micros(1)).fresh,
            [true, true]
        );
        assert_eq!(core.snapshot(pose_end).fresh, [false, true]);
        assert_eq!(core.deadline(pose_end), Some(source_end));
    }

    #[test]
    fn dual_worker_advances_initialized_filters_on_its_configured_stack() {
        let profile = known_mount_profile();
        let (service, inputs) = FusionService::with_config(FusionConfig {
            primary: profile,
            secondary: Some(profile),
            inbox_capacity: 8,
            publish_every_imu: 1,
            ..FusionConfig::default()
        });
        // Uses the production default: 128 KiB in optimized builds, 2 MiB in
        // debug builds. This is host execution evidence, not a target watermark.
        let mut handle = test_support::start(service);
        let input = constant_velocity_imu();
        let mut first_epoch = [None; 2];
        let mut updates_after_initialization = [0; 2];
        let mut latest = None;
        for sequence in 1..=160 {
            let timestamp_us = sequence * 10_000;
            if (sequence - 1) % 10 == 0 {
                assert_eq!(
                    inputs
                        .gnss
                        .submit(moving_fix((sequence - 1) / 10 + 1, timestamp_us,)),
                    Submit::Accepted
                );
            }
            let sample = ImuSample {
                sequence,
                timestamp_us,
                ..input
            };
            assert_eq!(inputs.imu.submit(sample), Submit::Accepted);
            assert_eq!(inputs.secondary_imu.submit(sample), Submit::Accepted);
            // Each batch contains two IMUs and at most one shared fix. Wait
            // for both owners' progress before admitting another small batch.
            let deadline = Instant::now() + Duration::from_secs(5);
            let snapshot = loop {
                let snapshot = test_support::next(&mut handle, deadline);
                if snapshot
                    .estimates
                    .iter()
                    .all(|state| state.is_some_and(|state| state.imu_sequence == sequence))
                {
                    break snapshot;
                }
            };
            for (index, state) in snapshot.estimates.into_iter().enumerate() {
                if let Some(solution) = state.unwrap().solution {
                    if first_epoch[index].is_some() {
                        updates_after_initialization[index] += 1;
                    } else {
                        first_epoch[index] = Some(solution.timestamp_us);
                    }
                }
            }
            latest = Some(snapshot);
        }
        for (index, state) in latest.unwrap().estimates.into_iter().enumerate() {
            let state = state.unwrap();
            assert!(state.navigation_usable);
            assert!(state.solution.unwrap().timestamp_us > first_epoch[index].unwrap());
            assert!(updates_after_initialization[index] >= 100);
            assert_eq!(state.imu_sequence, 160);
            assert_eq!(state.gnss_sequence, 16);
            assert_eq!(state.imu_discontinuities, 0);
            assert_eq!(state.rejected_imu, 0);
            assert_eq!(state.rejected_gnss, 0);
        }
        let stats = handle.stop().unwrap();
        assert_eq!(stats.inputs, 336);
        assert_eq!(stats.continuity_resets, 0);
    }

    #[test]
    fn shared_fix_reaches_both_estimators_even_when_the_reader_waits() {
        let (service, inputs) = FusionService::with_config(FusionConfig {
            secondary: Some(sensor_fusion::Config::default()),
            publish_every_imu: 1,
            ..FusionConfig::default()
        });
        assert_eq!(inputs.imu.submit(sample(11, 10_000)), Submit::Accepted);
        assert_eq!(
            inputs.secondary_imu.submit(sample(23, 9_615)),
            Submit::Accepted
        );
        assert_eq!(inputs.gnss.submit(fix()), Submit::Accepted);
        assert_eq!(inputs.gnss.submit(fix()), Submit::Accepted);
        let (wake, notifications) = std::sync::mpsc::channel();
        let mut handle = service
            .start_with_wake(move || {
                let _ = wake.send(());
            })
            .unwrap();
        for _ in 0..4 {
            notifications.recv_timeout(Duration::from_secs(1)).unwrap();
        }
        let snapshot = handle.try_latest().unwrap().unwrap();
        assert_eq!(handle.try_latest().unwrap(), None);
        assert_eq!(handle.latest().unwrap().unwrap(), snapshot);
        let states = snapshot.estimates;
        assert_eq!(states[0].unwrap().imu_sequence, 11);
        assert_eq!(states[1].unwrap().imu_sequence, 23);
        for state in states.into_iter().flatten() {
            assert_eq!(state.gnss_sequence, 1);
            assert_eq!(state.rejected_gnss, 1);
            assert_eq!(state.issue, Some(EstimatorIssue::GnssOutOfOrder));
        }
        let stats = handle.stop().unwrap();
        assert_eq!((stats.inputs, stats.outputs), (4, 4));
    }

    #[test]
    fn overflow_and_terminal_failure_remain_visible_without_an_inbox_slot() {
        let (service, inputs) = FusionService::with_config(FusionConfig {
            inbox_capacity: 1,
            secondary: Some(sensor_fusion::Config::default()),
            publish_every_imu: 1,
            ..FusionConfig::default()
        });
        assert_eq!(
            inputs.secondary_imu.submit(sample(1, 10_000)),
            Submit::Accepted
        );
        assert_eq!(inputs.imu.submit(sample(1, 10_000)), Submit::Dropped);
        inputs.imu.fail();
        let mut handle = test_support::start(service);
        let snapshot = test_support::next(&mut handle, Instant::now() + Duration::from_secs(1));
        assert_eq!(
            snapshot.estimates[0].unwrap().issue,
            Some(EstimatorIssue::SourceFailed)
        );
        assert_eq!(snapshot.estimates[1].unwrap().imu_sequence, 1);
        assert!(!snapshot.fresh[0]);
        handle.stop().unwrap();
    }

    #[test]
    fn invalid_secondary_configuration_fails_startup_and_joins() {
        let mut secondary = sensor_fusion::Config::default();
        secondary.timing.buffer_latency_s = f64::NAN;
        let (service, _) = FusionService::with_config(FusionConfig {
            secondary: Some(secondary),
            ..FusionConfig::default()
        });
        assert_eq!(
            service.start().err().unwrap().kind(),
            io::ErrorKind::InvalidInput
        );
    }
}
