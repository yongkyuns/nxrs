//! Bounded capture for the authenticated navigation telemetry export stream.
//!
//! Three exclusive acquisition publishers share a fixed scalar pool. The
//! communications owner builds bounded frames from published scalar records.
#[path = "export/policy.rs"]
mod policy;
#[cfg(feature = "probe")]
pub mod probe;
#[path = "export/protobuf.rs"]
mod protobuf;
pub use policy::{CaptureBudget, CaptureSetupError};

use crate::observations::Measurement;
use crate::telemetry::clock::ClockAnchor;
use messaging::pooled::{self, Notify, StartError, Status};
use std::io;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, OnceLock,
};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

/// Magic bytes identifying a binary sensor-export request.
pub const REQUEST_PREFIX: &[u8; 4] = b"NXRS";
/// Complete request length including the protocol version byte.
pub const REQUEST_LEN: usize = REQUEST_PREFIX.len() + 1;
const BATCH: usize = 16;
const RECORD_HEADER: usize = 13;
const IMU_BYTES: usize = RECORD_HEADER + 24;
const GNSS_BYTES: usize = RECORD_HEADER + 20;
const TEMPERATURE_BYTES: usize = RECORD_HEADER + 8;
// The pool stores milliseconds converted from a u64 microsecond clock, so
// bit 63 cannot occur in a real timestamp. Reserve it for the typed
// temperature record without enlarging every retained motion sample.
const TEMPERATURE_RECORD: u64 = 1 << 63;
const TEMPERATURE_UNAVAILABLE: u32 = 0x7fc0_0000;
// A GNSS fix occupies two existing scalar slots. The second carries the
// ellipsoid height, NED velocity and three receiver accuracy estimates.
// Each pair costs fewer wire bytes than two full IMU records.
const GNSS_EXTENDED_BYTES: usize = RECORD_HEADER + 56;
const CAPTURE_TIME: u32 = 1 << 10;
const ALTITUDE: u32 = 1 << 11;
const VELOCITY: u32 = 1 << 12;
const ACCURACY_BITS: [u32; 3] = [1 << 13, 1 << 14, 1 << 15];
const UTC_UNAVAILABLE: i64 = i64::MIN;
const DELTA: u8 = 0x80;
const COUNTS: u8 = 0x40;
const NO_UTC: u8 = 0x20;
/// Maximum encoded sensor-export batch size in bytes.
pub const MAX_BYTES: usize = 4 + 8 + BATCH * IMU_BYTES;

/// Admission and retained-storage choices supplied by the application.
/// Rates are in millihertz. Each configured temperature source reserves an
/// extra 1 Hz record. An absent IMU or zero GNSS rate contributes no
/// assumed traffic to the admission budget.
/// The caller connects only the corresponding configured source callbacks;
/// these declarations do not impose per-sample rate limits or disable a lane.
/// Actual traffic exceeding the fixed pool still terminates export on overflow.
pub struct CaptureConfig {
    /// Optional per-IMU acceleration and gyro scale factors represented as `f32` bit patterns.
    pub scales: [Option<[u32; 2]>; 2],
    /// Configured IMU rates in millihertz, absent for unconfigured lanes.
    pub imu_rates_millihz: [Option<u32>; 2],
    /// Whether each IMU also emits die-temperature records.
    pub temperature_sources: [bool; 2],
    /// Configured GNSS rate in millihertz; zero reserves no GNSS traffic.
    pub gnss_rate_millihz: u32,
    /// Whether to reserve retained full-rate export storage at startup.
    pub reserve_export: bool,
    /// Maximum admitted storage and required stall/burst coverage.
    pub budget: CaptureBudget,
}

/// Sensor-export wire encoding selection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Version {
    /// Legacy fixed-width sample records.
    Fixed = 1,
    /// Compact sample batches.
    Compact = 2,
    /// Compact batches with time mapping.
    Timed = 3,
    /// Extended GNSS legacy format; not selected by incoming version negotiation.
    Gnss = 4,
    /// Versioned Protobuf sensor batches.
    Protobuf = 5,
}

impl Version {
    /// Resolve a supported version byte from a peer's export request.
    pub fn from_request(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Fixed),
            2 => Some(Self::Compact),
            3 => Some(Self::Timed),
            5 => Some(Self::Protobuf),
            _ => None,
        }
    }

    fn timed(self) -> bool {
        matches!(self, Self::Timed | Self::Gnss | Self::Protobuf)
    }

    fn extended_gnss(self) -> bool {
        matches!(self, Self::Gnss | Self::Protobuf)
    }

    /// Return the default batching wait interval for this encoding.
    pub fn batch_interval(self) -> Duration {
        Duration::from_millis(if self.timed() { 75 } else { 40 })
    }
}

#[derive(Clone, Copy)]
pub(crate) struct BatchPlan {
    pub slots: usize,
    pub bytes: usize,
    pub interval: Duration,
}

impl BatchPlan {
    pub fn standard(version: Version) -> Self {
        Self {
            slots: BATCH,
            bytes: MAX_BYTES,
            interval: version.batch_interval(),
        }
    }

    pub fn delay(self, remaining: usize) -> Duration {
        if remaining >= self.slots {
            Duration::ZERO
        } else if self.bytes == MAX_BYTES {
            self.interval
        } else {
            self.interval * (self.slots - remaining) as u32 / self.slots as u32
        }
    }
}

/// Output of encoding one sensor-export batch.
pub struct Batch {
    /// Number of valid encoded bytes.
    pub len: usize,
    /// Whether this batch marks the terminal end of capture.
    pub terminal: bool,
}

/// Read-only product state remains useful when export storage is not reserved.
struct CaptureShared {
    sensor_failed: AtomicBool,
    temperatures: AtomicBool,
    temperature_sources: [bool; 2],
    extended_gnss: AtomicBool,
    owner: OnceLock<Mutex<Thread>>,
    scales: [Option<[u32; 2]>; 2],
    clock: OnceLock<ClockAnchor>,
}

struct CaptureWake(Arc<CaptureShared>);

impl Notify for CaptureWake {
    fn wake_on_publication(&self) -> bool {
        false
    }

    fn notify(&self) {
        self.0.notify_owner();
    }
}

/// The sole pool consumer moves with its caller through spawn and joined handoff.
pub struct Capture {
    owner: Option<pooled::Owner<CaptureWake>>,
    shared: Arc<CaptureShared>,
    retiring: bool,
    pending_gnss: Option<pooled::Record>,
    rates_millihz: [u32; 3],
    protobuf_blocks: Vec<protobuf::ImuBlocks>,
}

/// A source-owned callback endpoint. It is neither Clone nor Sync.
pub struct CapturePublisher {
    publisher: Option<pooled::Publisher<CaptureWake>>,
    source: u8,
    next_motion_sequence: u32,
    shared: Arc<CaptureShared>,
}

/// Read-only snapshot access to shared capture settings and clock mapping.
#[derive(Clone)]
pub struct CaptureView(Arc<CaptureShared>);

impl CaptureView {
    /// Read the established monotonic-to-UTC clock anchor, when available.
    pub fn clock(&self) -> Option<ClockAnchor> {
        self.0.clock.get().copied()
    }

    /// Close export admission after a terminal sensor startup or join failure.
    pub fn sensor_failed(&self) {
        self.0.sensor_failed();
    }
}

impl CaptureShared {
    fn sensor_failed(&self) {
        if !self.sensor_failed.swap(true, Ordering::AcqRel) {
            self.notify_owner();
        }
    }

    fn register_owner(&self) {
        // Only the joined owner may replace this destination. Initialize and
        // prewarm native mutex storage on that worker before publishing it.
        let current = thread::current();
        let owner = self.owner.get_or_init(|| {
            let owner = Mutex::new(current.clone());
            drop(owner.lock().unwrap());
            owner
        });
        let retired = std::mem::replace(&mut *owner.lock().unwrap(), current);
        drop(retired);
    }

    fn notify_owner(&self) {
        // Terminal state precedes this hint. No acquisition callback
        // waits for replacement or clones/retires a Thread. Active work and
        // pending cancellation retain a bounded owner polling deadline.
        if let Some(owner) = self.owner.get() {
            if let Ok(owner) = owner.try_lock() {
                owner.unpark();
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Source {
    Imu(u8),
    Gnss,
    Temperature(u8),
}

impl Source {
    fn tag(self) -> u8 {
        match self {
            Self::Imu(index) => 1 + index,
            Self::Gnss => 3,
            Self::Temperature(index) => 4 + index,
        }
    }
}

#[derive(Clone, Copy)]
struct Sample {
    time: u64,
    sequence: u32,
    source: Source,
    values: [u32; 6],
}

impl From<Measurement> for Sample {
    fn from(sample: Measurement) -> Self {
        match sample {
            Measurement::Imu(index, sample) => {
                let [ax, ay, az] = sample.accel_mps2.map(f32::to_bits);
                let [gx, gy, gz] = sample.gyro_rps.map(f32::to_bits);
                Self {
                    time: sample.timestamp_us / 1_000,
                    sequence: sample.sequence as u32,
                    source: Source::Imu(index as u8),
                    values: [ax, ay, az, gx, gy, gz],
                }
            }
            Measurement::Temperature(index, reading) => Self {
                time: reading.timestamp_us / 1_000,
                sequence: reading.sequence as u32,
                source: Source::Temperature(index as u8),
                values: [
                    reading
                        .temperature_c
                        .map_or(TEMPERATURE_UNAVAILABLE, f32::to_bits),
                    (reading.timestamp_us % 1_000) as u32,
                    reading.sequence as u32,
                    0,
                    0,
                    0,
                ],
            },
            Measurement::Gnss(fix) => {
                let lat = fix.latitude_deg.to_bits();
                let lon = fix.longitude_deg.to_bits();
                Self {
                    time: fix.timestamp_us / 1_000,
                    sequence: fix.sequence as u32,
                    source: Source::Gnss,
                    values: [
                        lat as u32,
                        (lat >> 32) as u32,
                        lon as u32,
                        (lon >> 32) as u32,
                        fix.speed_mps.to_bits(),
                        0,
                    ],
                }
            }
        }
    }
}

impl From<pooled::Captured> for Sample {
    fn from(sample: pooled::Captured) -> Self {
        let time = u64::from(sample.record.words[0]) | (u64::from(sample.record.words[1]) << 32);
        let temperature = time & TEMPERATURE_RECORD != 0;
        let values: [u32; 6] = sample.record.words[2..].try_into().unwrap();
        Self {
            time: time & !TEMPERATURE_RECORD,
            sequence: if temperature {
                values[2]
            } else {
                sample.record.sequence
            },
            source: match sample.source {
                0 | 1 if temperature => Source::Temperature(sample.source),
                0 | 1 => Source::Imu(sample.source),
                2 => Source::Gnss,
                _ => unreachable!("unconfigured capture source"),
            },
            values,
        }
    }
}

impl Sample {
    fn record(self) -> pooled::Record {
        let time = self.time
            | if matches!(self.source, Source::Temperature(_)) {
                TEMPERATURE_RECORD
            } else {
                0
            };
        pooled::Record {
            sequence: self.sequence,
            words: [
                time as u32,
                (time >> 32) as u32,
                self.values[0],
                self.values[1],
                self.values[2],
                self.values[3],
                self.values[4],
                self.values[5],
            ],
        }
    }
}

/// The original five GNSS words keep their wire layout. The spare word
/// records sub-millisecond capture time and which following scalars exist.
fn gnss_details(fix: gnss::GnssFix) -> (u32, [u32; 8]) {
    let mut metadata = (fix.timestamp_us % 1000) as u32;
    if fix.is_capture_time {
        metadata |= CAPTURE_TIME;
    }
    let mut words = [0; 8];
    if let Some(height) = fix.altitude_m.filter(|height| height.is_finite()) {
        metadata |= ALTITUDE;
        let bits = height.to_bits();
        words[..2].copy_from_slice(&[bits as u32, (bits >> 32) as u32]);
    }
    if let Some(velocity) = fix
        .velocity_ned_mps
        .filter(|v| v.iter().all(|x| x.is_finite()))
    {
        metadata |= VELOCITY;
        words[2..5].copy_from_slice(&velocity.map(f32::to_bits));
    }
    if let Some(quality) = fix.quality {
        for (index, value) in [
            quality.horizontal_accuracy_m,
            quality.vertical_accuracy_m,
            quality.speed_accuracy_mps,
        ]
        .into_iter()
        .enumerate()
        {
            if value.is_finite() && value >= 0.0 {
                metadata |= ACCURACY_BITS[index];
                words[5 + index] = value.to_bits();
            }
        }
    }
    (metadata, words)
}

/// A fix is complete only after both same-sequence slots arrive. If either
/// offer is rejected, the capture pool retains the terminal loss key; the
/// owner discards an incomplete pair on retirement. No IMU slot is enlarged.
fn offer_measurement(
    publisher: &mut pooled::Publisher<CaptureWake>,
    epoch: u32,
    measurement: Measurement,
    extended_gnss: bool,
    mut offer: impl FnMut(
        &mut pooled::Publisher<CaptureWake>,
        u32,
        pooled::Record,
    ) -> Result<(), pooled::Rejected>,
) -> Result<(), pooled::Rejected> {
    let mut sample = Sample::from(measurement);
    if let Measurement::Gnss(fix) = measurement {
        if !extended_gnss {
            return offer(publisher, epoch, sample.record());
        }
        let (metadata, words) = gnss_details(fix);
        sample.values[5] = metadata;
        offer(publisher, epoch, sample.record())?;
        offer(
            publisher,
            epoch,
            pooled::Record {
                sequence: sample.sequence,
                words,
            },
        )
    } else {
        offer(publisher, epoch, sample.record())
    }
}

impl CapturePublisher {
    /// Publish one normalized measurement on its configured source endpoint.
    ///
    /// # Panics
    ///
    /// Panics if an IMU ordinal is outside the protocol's two IMU lanes or the
    /// measurement belongs to a different endpoint. Source wiring is fixed at
    /// composition time; the GNSS lane cannot accept IMU measurements.
    pub fn record(&mut self, measurement: Measurement) {
        // Capture the epoch before scalar conversion so a paused callback
        // cannot submit old work after a reconnect opens a different epoch.
        let epoch = self
            .publisher
            .as_ref()
            .map(pooled::Publisher::captured_epoch);
        let source = match measurement {
            Measurement::Imu(index, _) | Measurement::Temperature(index, _) => {
                assert!(index < 2, "capture supports only IMU lanes 0 and 1");
                index
            }
            Measurement::Gnss(_) => 2,
        };
        assert_eq!(source, usize::from(self.source), "capture source mismatch");
        if let Measurement::Imu(_, sample) = measurement {
            self.next_motion_sequence = (sample.sequence as u32).wrapping_add(1);
        }
        if matches!(measurement, Measurement::Temperature(_, _))
            && (!self.shared.temperature_sources[source]
                || !self.shared.temperatures.load(Ordering::Acquire))
        {
            return;
        }
        if let Measurement::Gnss(fix) = measurement {
            if let Some(anchor) = fix
                .receiver_utc_ms
                .and_then(|utc| ClockAnchor::new(fix.timestamp_us / 1000, utc))
            {
                let _ = self.shared.clock.set(anchor);
            }
        }
        if let (Some(publisher), Some(epoch)) = (self.publisher.as_mut(), epoch) {
            // Closed is normal outside an export. Full retains the exact first
            // missing key in the pool; the owner emits it after admitted work.
            if matches!(measurement, Measurement::Temperature(_, _)) {
                let mut record = Sample::from(measurement).record();
                // The pool terminal key identifies the first absent motion sample
                // when a temperature record fills the lane before that sample.
                // The temperature sequence is retained independently in its payload.
                record.sequence = self.next_motion_sequence;
                let _ = publisher.offer(epoch, record);
            } else {
                let extended = source == 2 && self.shared.extended_gnss.load(Ordering::Relaxed);
                let _ = offer_measurement(
                    publisher,
                    epoch,
                    measurement,
                    extended,
                    pooled::Publisher::offer,
                );
            }
        }
    }

    /// Retain a sensor source failure and notify the capture owner.
    pub fn sensor_failed(&self) {
        self.shared.sensor_failed();
    }
}

impl ::telemetry::logs::Sink<Measurement> for CapturePublisher {
    fn record(&mut self, value: Measurement) {
        CapturePublisher::record(self, value);
    }

    fn source_failed(&mut self) {
        self.sensor_failed();
    }
}

/// Fully qualified capability schema carried in the generic log framing.
pub const SENSOR_BATCH_SCHEMA: &str = "nxrs.telemetry.v1.SensorBatch";

/// Ordered Protobuf log source for the selected gateway route. The capture
/// arena is still exclusively owned by the existing communications worker.
/// Re-advertise the scales on connection replacement; capture can retain
/// its bounded backlog while the transport reconnects.
pub struct CaptureLog {
    capturing: bool,
    advertised: bool,
    next_batch: Instant,
}

impl CaptureLog {
    /// Create a log publication owner due for its first capture attempt at the supplied
    /// instant.
    pub fn new(now: Instant) -> Self {
        Self {
            capturing: false,
            advertised: false,
            next_batch: now,
        }
    }

    /// Reset advertisement state when switching telemetry streams.
    pub fn reset_stream(&mut self) {
        self.advertised = false;
    }

    /// Return the next scheduled capture-log offer attempt.
    pub fn next_attempt(&self) -> Instant {
        self.next_batch
    }

    /// Attempt to publish a bounded sensor batch into the existing telemetry log stream.
    pub fn offer<const N: usize>(
        &mut self,
        stream: &mut ::telemetry::logs::Stream<N>,
        capture: &mut Capture,
        now: Instant,
    ) -> io::Result<bool> {
        let due = now >= self.next_batch;
        let next = now + Version::Protobuf.batch_interval();
        if capture.failed() {
            if self.capturing {
                capture.finish();
                self.capturing = false;
            }
            self.next_batch = next;
            return Ok(false);
        }
        if !self.capturing {
            if !capture.enable_version_with_temperatures(Version::Protobuf, true)? {
                self.next_batch = next;
                return Ok(false);
            }
            self.capturing = true;
            self.advertised = false;
        }
        if !self.advertised {
            let admitted = stream.offer_proto(now, "nxrs.telemetry.v1.CaptureInfo", |bytes| {
                protobuf::capture_info(capture, bytes).map(Some)
            })?;
            self.advertised = admitted;
            self.next_batch = next;
            return Ok(admitted);
        }
        let mut terminal = false;
        let admitted = stream.offer_proto(now, SENSOR_BATCH_SCHEMA, |bytes| {
            let Some(batch) = capture.take_proto(bytes, due)? else {
                return Ok(None);
            };
            terminal = batch.terminal;
            Ok(Some(batch.len))
        })?;
        if admitted || due {
            self.next_batch = next;
        }
        if terminal {
            capture.finish();
            self.capturing = false;
        }
        Ok(admitted)
    }
}

impl Capture {
    /// Reserve before starting acquisition. Enabled export retains its bounded
    /// pool in active and idle epochs until the last owner/publisher is dropped.
    /// Scalar arenas use fallible reservation; Arc control allocation follows
    /// Rust's ordinary infallible allocation contract.
    pub fn new(
        config: CaptureConfig,
    ) -> Result<(Self, [CapturePublisher; pooled::SOURCES]), CaptureSetupError> {
        let capacity = if config.reserve_export {
            config.budget.validate(
                std::array::from_fn(|index| {
                    config.imu_rates_millihz[index].map(|rate| {
                        if rate != 0 && config.temperature_sources[index] {
                            rate.saturating_add(1_000)
                        } else {
                            rate
                        }
                    })
                }),
                config.gnss_rate_millihz,
            )?
        } else {
            0
        };
        if config.reserve_export {
            let required = pooled::required_bytes_for::<CaptureWake>(capacity)
                .ok_or(CaptureSetupError::InvalidCapacity(capacity))?;
            if required > config.budget.max_requested_bytes {
                return Err(CaptureSetupError::Pool {
                    capacity,
                    cause: pooled::SetupError::BudgetExceeded {
                        required,
                        maximum: config.budget.max_requested_bytes,
                    },
                });
            }
        }
        let mut protobuf_blocks = Vec::new();
        if config.reserve_export {
            protobuf_blocks.try_reserve_exact(1).map_err(|cause| {
                CaptureSetupError::ProtobufWorkspace {
                    bytes: std::mem::size_of::<protobuf::ImuBlocks>(),
                    cause,
                }
            })?;
            protobuf_blocks.push(protobuf::ImuBlocks::default());
        }
        let shared = Arc::new(CaptureShared {
            sensor_failed: AtomicBool::new(false),
            temperatures: AtomicBool::new(false),
            temperature_sources: config.temperature_sources,
            extended_gnss: AtomicBool::new(false),
            owner: OnceLock::new(),
            scales: config.scales,
            clock: OnceLock::new(),
        });
        let (owner, publishers) = if config.reserve_export {
            let (owner, publishers) = pooled::channel_with_capacity(
                capacity,
                pooled::RetainedBudget {
                    max_requested_bytes: config.budget.max_requested_bytes,
                },
                CaptureWake(shared.clone()),
            )
            .map_err(|cause| CaptureSetupError::Pool { capacity, cause })?;
            (Some(owner), publishers.map(Some))
        } else {
            (None, [None, None, None])
        };
        let mut source = 0;
        let publishers = publishers.map(|publisher| {
            let endpoint = CapturePublisher {
                publisher,
                source,
                next_motion_sequence: 1,
                shared: shared.clone(),
            };
            source += 1;
            endpoint
        });
        Ok((
            Self {
                owner,
                shared,
                retiring: false,
                pending_gnss: None,
                rates_millihz: [
                    config.imu_rates_millihz[0].unwrap_or(0),
                    config.imu_rates_millihz[1].unwrap_or(0),
                    config.gnss_rate_millihz,
                ],
                protobuf_blocks,
            },
            publishers,
        ))
    }

    /// Return a read-only view of the shared capture settings and clock anchor.
    pub fn view(&self) -> CaptureView {
        CaptureView(self.shared.clone())
    }

    /// Return the configured per-IMU acceleration and gyro scale factors.
    pub fn scales(&self) -> [Option<[u32; 2]>; 2] {
        self.shared.scales
    }

    /// Read the established monotonic-to-UTC clock anchor, when available.
    pub fn clock(&self) -> Option<ClockAnchor> {
        self.shared.clock.get().copied()
    }

    /// Register the calling thread as the capture owner to wake on publication progress.
    pub fn register_owner(&self) {
        self.shared.register_owner();
    }

    /// Consume a capture lifecycle wake. Ordinary records are drained on the
    /// active transport's service deadline.
    pub fn take_ready(&mut self) -> bool {
        self.owner.as_mut().is_some_and(pooled::Owner::take_ready)
    }

    /// Whether capture has retained a sensor or admission failure.
    pub fn failed(&self) -> bool {
        self.shared.sensor_failed.load(Ordering::Acquire)
    }

    /// False means an earlier cancellation is still retiring. The request
    /// remains pending in the radio session; other communications keeps running.
    pub fn enable(&mut self) -> io::Result<bool> {
        self.enable_version(Version::Timed)
    }

    /// Enable capture for a negotiated session. Use the same GNSS mode in take.
    pub fn enable_version(&mut self, version: Version) -> io::Result<bool> {
        self.enable_version_with_temperatures(version, false)
    }

    pub(crate) fn enable_version_with_temperatures(
        &mut self,
        version: Version,
        temperatures: bool,
    ) -> io::Result<bool> {
        if self.failed() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        if self.retire() {
            return Ok(false);
        }
        let owner = self.owner.as_mut().ok_or(io::ErrorKind::Unsupported)?;
        // Publish the mode before opening the epoch. A publisher acquires the
        // epoch before reading the mode; prior-epoch offers are rejected.
        if owner.status() == Status::Inactive {
            self.shared
                .extended_gnss
                .store(version.extended_gnss(), Ordering::Relaxed);
            self.shared
                .temperatures
                .store(temperatures, Ordering::Release);
        }
        match owner.begin() {
            Ok(_) => {
                self.pending_gnss = None;
                Ok(true)
            }
            Err(StartError::Pending) => Ok(false),
            Err(StartError::Disconnected) => Err(io::ErrorKind::NotConnected.into()),
            Err(StartError::Exhausted) => Err(io::Error::other("capture epoch budget exhausted")),
        }
    }

    /// Close capture admission and initiate retirement. Return the peak occupied slot count for this epoch.
    pub fn finish(&mut self) -> usize {
        self.pending_gnss = None;
        let Some(owner) = &mut self.owner else {
            return 0;
        };
        let high_water = owner.high_water();
        if owner.status() != Status::Inactive {
            owner.cancel();
            self.shared.temperatures.store(false, Ordering::Release);
            self.retiring = true;
            self.retire();
        }
        high_water
    }

    /// Actual retained sample slots, or zero when export was not reserved.
    pub fn capacity(&self) -> usize {
        self.owner.as_ref().map_or(0, pooled::Owner::capacity)
    }

    /// Drain only published work without waiting for a preempted producer.
    /// The caller includes a bounded deadline while this returns true.
    pub fn retire(&mut self) -> bool {
        if !self.retiring {
            return false;
        }
        let owner = self.owner.as_mut().unwrap();
        for _ in 0..owner.capacity() {
            if owner.poll().is_none() {
                break;
            }
        }
        if matches!(owner.status(), Status::Overflow(_) | Status::Cancelled) {
            owner.finish().expect("quiescent capture retirement");
            self.retiring = false;
        }
        self.retiring
    }

    /// Whether retained producer storage is still awaiting retirement.
    pub fn retirement_pending(&self) -> bool {
        self.retiring
    }

    /// Estimate useful batch sizes from the configured rates. Actual encoding
    /// still checks every record because delta headers and counts are optional.
    pub(crate) fn batch_plan(
        &self,
        version: Version,
        packet_bytes: Option<usize>,
        overhead: usize,
    ) -> BatchPlan {
        let standard = BatchPlan::standard(version);
        let Some(packet_bytes) = packet_bytes.filter(|&size| size >= overhead + 12 + IMU_BYTES)
        else {
            return standard;
        };
        if !version.timed() {
            return standard;
        }
        let packet_bytes = packet_bytes.min(MAX_BYTES + overhead);
        // Full first header for every active IMU; GNSS normally has a full
        // header already because successive fixes exceed the delta time range.
        let mut fixed = overhead + 12;
        let mut slot_rate = 0u64;
        let mut byte_rate = 0u64;
        for (index, rate) in self.rates_millihz.into_iter().map(u64::from).enumerate() {
            slot_rate += rate;
            let bytes = if index == 2 {
                if version.extended_gnss() {
                    slot_rate += rate;
                    GNSS_EXTENDED_BYTES + if version == Version::Protobuf { 16 } else { 0 }
                } else {
                    GNSS_BYTES
                }
            } else {
                if rate != 0 {
                    fixed += RECORD_HEADER - 2;
                }
                if self.shared.scales[index].is_some() {
                    14
                } else {
                    26
                }
            };
            byte_rate += rate * bytes as u64;
            if index < 2
                && rate != 0
                && self.shared.temperature_sources[index]
                && self.shared.temperatures.load(Ordering::Acquire)
            {
                slot_rate += 1_000;
                byte_rate += 1_000
                    * if version == Version::Protobuf {
                        26
                    } else {
                        TEMPERATURE_BYTES as u64
                    };
            }
        }
        if slot_rate == 0 {
            return standard;
        }
        // Maximize nominal samples per notification within the existing batch
        // bound. Prefer larger batches on ties to amortize TLS and headers.
        let packets = |slots: usize| {
            (fixed + (byte_rate * slots as u64).div_ceil(slot_rate) as usize).div_ceil(packet_bytes)
        };
        // Do not plan around a batch that cannot fill before its latency bound.
        let max_slots = (slot_rate * standard.interval.as_millis() as u64)
            .div_ceil(1_000_000)
            .clamp(2, BATCH as u64) as usize;
        let mut slots = max_slots;
        let mut count = packets(slots);
        for candidate in (2..max_slots).rev() {
            let candidate_count = packets(candidate);
            if candidate * count > slots * candidate_count {
                slots = candidate;
                count = candidate_count;
            }
        }
        BatchPlan {
            slots,
            bytes: (count * packet_bytes - overhead).min(MAX_BYTES),
            interval: standard.interval.min(Duration::from_micros(
                (slots as u64 * 1_000_000_000).div_ceil(slot_rate),
            )),
        }
    }

    pub(crate) fn ready_slots(&self) -> usize {
        if self.retiring {
            return 0;
        }
        self.owner.as_ref().map_or(0, |owner| {
            owner.published_len() + usize::from(self.pending_gnss.is_some())
        })
    }

    /// Encode a bounded batch into caller-owned output when sufficient data is ready or a
    /// deadline is due.
    pub fn take(
        &mut self,
        output: &mut [u8; MAX_BYTES],
        due: bool,
        version: Version,
    ) -> io::Result<Option<Batch>> {
        self.take_bounded(output, due, version, BatchPlan::standard(version))
    }

    /// Encode the existing bounded SensorBatch into an opaque log payload.
    /// Reuse the qualified capture encoder and remove its legacy radio header.
    pub fn take_proto(&mut self, output: &mut [u8], due: bool) -> io::Result<Option<Batch>> {
        let bytes: &mut [u8; MAX_BYTES] = output
            .get_mut(..MAX_BYTES)
            .ok_or(io::ErrorKind::InvalidInput)?
            .try_into()
            .unwrap();
        let Some(batch) = self.take(bytes, due, Version::Protobuf)? else {
            return Ok(None);
        };
        bytes.copy_within(4..batch.len, 0);
        Ok(Some(Batch {
            len: batch.len - 4,
            terminal: batch.terminal,
        }))
    }

    pub(crate) fn take_bounded(
        &mut self,
        output: &mut [u8; MAX_BYTES],
        due: bool,
        version: Version,
        plan: BatchPlan,
    ) -> io::Result<Option<Batch>> {
        if self.retiring {
            return Ok(None);
        }
        let Some(owner) = self.owner.as_mut() else {
            return Ok(None);
        };
        if version.extended_gnss() != self.shared.extended_gnss.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // Count physical slots, including the retained partial fix. Two GNSS
        // slots occupy at most 69 wire bytes versus 74 for two float IMUs.
        // This preserves MAX_BYTES even when a pair spans service turns.
        let count = owner
            .published_len()
            .min(plan.slots - usize::from(self.pending_gnss.is_some()));
        let status = owner.status();
        // Per-source FIFO is retained; the owner fairly interleaves independent
        // sources. No record waits behind an unpublished slot in another lane.
        if count + usize::from(self.pending_gnss.is_some()) < plan.slots
            && !due
            && matches!(status, Status::Open | Status::Inactive)
        {
            return Ok(None);
        }
        if count == 0 {
            if status == Status::Cancelled {
                // A vanished or unwinding producer cannot leave a successful
                // export apparently live forever. No missing key is invented.
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            let Status::Overflow(missing) = status else {
                return Ok(None);
            };
            let len = match version {
                Version::Fixed => 4,
                Version::Protobuf => {
                    4 + protobuf::overflow(&mut output[4..], missing.source + 1, missing.sequence)
                }
                Version::Compact | Version::Timed | Version::Gnss => {
                    output[4] = missing.source + 1;
                    output[5..9].copy_from_slice(&missing.sequence.to_le_bytes());
                    9
                }
            };
            self.pending_gnss = None;
            header(output, version, len);
            return Ok(Some(Batch {
                len,
                terminal: true,
            }));
        }
        let timed = version.timed();
        let clock = self.shared.clock.get().copied();
        let mut previous = [None::<(u32, u64)>; 5];
        let mut end = 4;
        if version == Version::Protobuf {
            self.protobuf_blocks
                .first_mut()
                .expect("reserved protobuf workspace")
                .clear();
            end += protobuf::clock(&mut output[end..], clock);
        } else if timed {
            output[end..end + 8].copy_from_slice(
                &clock
                    .map_or(UTC_UNAVAILABLE, |anchor| anchor.offset_ms)
                    .to_le_bytes(),
            );
            end += 8;
        }
        let start = end;
        for _ in 0..count {
            let mut invalid_pair = false;
            let accepted = owner.poll_if(|captured| {
                let (sample, details) = if captured.source == 2 && version.extended_gnss() {
                    let Some(base) = self.pending_gnss else {
                        self.pending_gnss = Some(captured.record);
                        return true;
                    };
                    if base.sequence != captured.record.sequence {
                        invalid_pair = true;
                        return false;
                    }
                    (
                        Sample::from(pooled::Captured {
                            source: 2,
                            record: base,
                        }),
                        Some(captured.record.words),
                    )
                } else {
                    (Sample::from(captured), None)
                };
                let kind = sample.source.tag();
                let index = usize::from(kind - 1);
                let extended_gnss = kind == 3 && version.extended_gnss();
                let len = match kind {
                    3 if extended_gnss => GNSS_EXTENDED_BYTES - 32,
                    3 => GNSS_BYTES,
                    1 | 2 => IMU_BYTES,
                    _ => TEMPERATURE_BYTES,
                };
                let sequence = sample.sequence;
                let time = sample.time;
                let last = &mut previous[index];
                let delta = last
                    .filter(|(seq, _)| {
                        seq.wrapping_add(1) == sequence && !matches!(version, Version::Fixed)
                    })
                    .and_then(|(_, prior)| time.checked_sub(prior))
                    .and_then(|elapsed| u8::try_from(elapsed).ok());

                let mut payload = [0; IMU_BYTES - RECORD_HEADER];
                for (bytes, value) in payload.chunks_exact_mut(4).zip(sample.values) {
                    bytes.copy_from_slice(&value.to_le_bytes());
                }
                let payload = &payload[..len - RECORD_HEADER];
                let mut tag = kind;
                if timed && clock.is_some_and(|anchor| time < anchor.since_ms) {
                    tag |= NO_UTC;
                }
                let counts = if timed && kind <= 2 {
                    self.shared.scales[index].and_then(|scale| encode_counts(payload, scale))
                } else {
                    None
                };
                if version == Version::Protobuf {
                    let blocks = self
                        .protobuf_blocks
                        .first_mut()
                        .expect("reserved protobuf workspace");
                    let pending = blocks.len();
                    let limit = if end + pending == start {
                        MAX_BYTES
                    } else {
                        plan.bytes
                    };
                    if extended_gnss {
                        let Some(bytes) = output
                            .get_mut(end..limit.saturating_sub(pending))
                            .and_then(|output| {
                                protobuf::gnss(output, sample, details.expect("complete GNSS pair"))
                            })
                        else {
                            return false;
                        };
                        end += bytes;
                        self.pending_gnss = None;
                    } else if kind >= 4 {
                        let Some(bytes) = output
                            .get_mut(end..limit.saturating_sub(pending))
                            .and_then(|output| protobuf::temperature(output, sample, kind - 3))
                        else {
                            return false;
                        };
                        end += bytes;
                    } else if !blocks.add(index, sample, *last, counts, limit.saturating_sub(end)) {
                        return false;
                    }
                    *last = Some((sequence, time));
                    return true;
                }
                let payload = counts.as_ref().map_or(payload, |bytes| bytes.as_slice());
                let header_bytes = if delta.is_some() {
                    2
                } else if timed {
                    13
                } else {
                    9
                };
                let record_bytes =
                    header_bytes + payload.len() + if extended_gnss { 32 } else { 0 };
                // A frame always makes progress, including on a link whose limit
                // cannot contain a full first record. Keep a rejected record in
                // the pool until the next frame; never split a GNSS fix.
                if end != start && end + record_bytes > plan.bytes {
                    return false;
                }
                *last = Some((sequence, time));
                if extended_gnss {
                    self.pending_gnss = None;
                }
                if counts.is_some() {
                    tag |= COUNTS;
                }
                if let Some(delta) = delta {
                    output[end] = tag | DELTA;
                    output[end + 1] = delta;
                    end += 2;
                } else {
                    output[end] = tag;
                    output[end + 1..end + 5].copy_from_slice(&sequence.to_le_bytes());
                    let time_bytes = if timed { 8 } else { 4 };
                    output[end + 5..end + 5 + time_bytes]
                        .copy_from_slice(&time.to_le_bytes()[..time_bytes]);
                    end += 5 + time_bytes;
                }
                output[end..end + payload.len()].copy_from_slice(payload);
                end += payload.len();
                if extended_gnss {
                    for word in details.expect("complete GNSS pair") {
                        output[end..end + 4].copy_from_slice(&word.to_le_bytes());
                        end += 4;
                    }
                }
                true
            });
            if invalid_pair {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if accepted.is_none() {
                break;
            }
        }
        if version == Version::Protobuf {
            end += self
                .protobuf_blocks
                .first()
                .expect("reserved protobuf workspace")
                .finish(&mut output[end..]);
        }
        if end == start {
            return Ok(None);
        }
        header(output, version, end);
        Ok(Some(Batch {
            len: end,
            terminal: false,
        }))
    }
}

/// Encode only if the decoder's multiplication reproduces every f32 bit.
/// Other HALs and measurements outside the declared grid keep their floats.
fn encode_counts(payload: &[u8], scale: [u32; 2]) -> Option<[u8; 12]> {
    let mut counts = [0; 12];
    let scale = scale.map(f32::from_bits);
    for (axis, bytes) in payload.chunks_exact(4).enumerate() {
        let bits = u32::from_le_bytes(bytes.try_into().unwrap());
        let scale = scale[axis / 3];
        let count = (f32::from_bits(bits) / scale).round() as i16;
        if (f32::from(count) * scale).to_bits() != bits {
            return None;
        }
        counts[axis * 2..axis * 2 + 2].copy_from_slice(&count.to_le_bytes());
    }
    Some(counts)
}

fn header(output: &mut [u8; MAX_BYTES], version: Version, len: usize) {
    output[..2].copy_from_slice(&[0xa5, version as u8]);
    output[2..4].copy_from_slice(&((len - 4) as u16).to_le_bytes());
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use messaging::pooled::Stage;
    use std::sync::mpsc;
    use std::time::Instant;

    pub(crate) fn fixture(scales: [Option<[u32; 2]>; 2]) -> (Capture, [CapturePublisher; 3]) {
        Capture::new(config(scales, [Some(100_000); 2], true)).unwrap()
    }

    pub(crate) fn config(
        scales: [Option<[u32; 2]>; 2],
        imu_rates_millihz: [Option<u32>; 2],
        reserve_export: bool,
    ) -> CaptureConfig {
        CaptureConfig {
            scales,
            imu_rates_millihz,
            temperature_sources: [false; 2],
            gnss_rate_millihz: 2_000,
            reserve_export,
            budget: CaptureBudget {
                max_requested_bytes: 22 * 1024,
                stall_ms: 2_000,
                burst_records: 64,
            },
        }
    }

    pub(crate) fn fix(sequence: u64) -> Measurement {
        Measurement::Gnss(gnss::GnssFix {
            sequence,
            timestamp_us: sequence * 500_000,
            is_capture_time: false,
            receiver_utc_ms: None,
            latitude_deg: 45.0,
            longitude_deg: -76.0,
            altitude_m: None,
            velocity_ned_mps: None,
            speed_mps: 2.0,
            course_rad: None,
            quality: None,
        })
    }

    pub(crate) fn imu(source: usize, sequence: u64, time: u64) -> Measurement {
        Measurement::Imu(
            source,
            imu::ImuSample {
                sequence,
                timestamp_us: time * 1_000 + 700,
                is_capture_time: true,
                sample_interval_us: 10_000,
                accel_mps2: [-4096.0, 0.0, 4095.875],
                gyro_rps: [-0.25, 1.0, 8191.75],
            },
        )
    }

    #[test]
    fn tracker_temperature_and_motion_fit_existing_capture_budget() {
        let mut config = config([None; 2], [Some(100_000); 2], true);
        config.temperature_sources = [true; 2];
        config.budget.max_requested_bytes = 44 * 1024;
        config.budget.stall_ms = 4_500;
        let (capture, _) = Capture::new(config).unwrap();
        assert_eq!(capture.capacity(), 992);

        let mut other = self::config([None; 2], [Some(104_000); 2], true);
        other.budget.max_requested_bytes = 44 * 1024;
        other.budget.stall_ms = 4_500;
        assert_eq!(Capture::new(other).unwrap().0.capacity(), 1018);
    }

    #[test]
    fn temperature_records_keep_sensor_sequence_and_full_capture_epoch() {
        let mut config = config([None; 2], [Some(100_000); 2], true);
        config.temperature_sources = [true; 2];
        let (mut capture, [mut primary, _secondary, _gnss]) = Capture::new(config).unwrap();
        let reading = Measurement::Temperature(
            0,
            imu::TemperatureReading {
                sequence: 7,
                timestamp_us: 1_234_567,
                temperature_c: Ok(32.0),
            },
        );
        let mut output = [0; MAX_BYTES];
        assert!(capture.enable().unwrap());
        primary.record(reading);
        assert!(capture
            .take(&mut output, true, Version::Timed)
            .unwrap()
            .is_none());
        capture.finish();
        assert!(capture
            .enable_version_with_temperatures(Version::Timed, true)
            .unwrap());
        primary.record(reading);
        let batch = capture
            .take(&mut output, true, Version::Timed)
            .unwrap()
            .unwrap();
        assert_eq!(&output[..4], &[0xa5, 3, 29, 0]);
        assert_eq!(output[12], 4);
        assert_eq!(&output[13..17], &7u32.to_le_bytes());
        assert_eq!(&output[17..25], &1234u64.to_le_bytes());
        assert_eq!(&output[25..29], &32.0f32.to_le_bytes());
        assert_eq!(&output[29..33], &567u32.to_le_bytes());
        assert_eq!(batch.len, 33);

        primary.record(imu(0, 91, 1240));
        primary.record(Measurement::Temperature(
            0,
            imu::TemperatureReading {
                sequence: 8,
                timestamp_us: 2_234_999,
                temperature_c: Err(imu::DeviceError::Io),
            },
        ));
        let batch = capture
            .take(&mut output, true, Version::Timed)
            .unwrap()
            .unwrap();
        assert_eq!(output[12], 1);
        assert_eq!(&output[13..17], &91u32.to_le_bytes());
        assert_eq!(output[49], 4);
        assert_eq!(&output[50..54], &8u32.to_le_bytes());
        assert_eq!(&output[62..66], &TEMPERATURE_UNAVAILABLE.to_le_bytes());
        assert_eq!(&output[66..70], &999u32.to_le_bytes());
        assert_eq!(batch.len, 70);
    }

    #[test]
    fn full_gnss_and_temperature_share_one_timed_batch() {
        let mut config = config([None; 2], [Some(100_000); 2], true);
        config.temperature_sources = [true; 2];
        let (mut capture, [mut primary, _secondary, mut gnss]) = Capture::new(config).unwrap();
        assert!(capture
            .enable_version_with_temperatures(Version::Gnss, true)
            .unwrap());
        primary.record(Measurement::Temperature(
            0,
            imu::TemperatureReading {
                sequence: 7,
                timestamp_us: 1_234_567,
                temperature_c: Ok(32.0),
            },
        ));
        gnss.record(fix(2));
        let mut output = [0; MAX_BYTES];
        let batch = capture
            .take(&mut output, true, Version::Gnss)
            .unwrap()
            .unwrap();
        assert_eq!(&output[..4], &[0xa5, 4, 98, 0]);
        assert_eq!(batch.len, 12 + 21 + 69);
        let mut at = 12;
        let mut tags = Vec::new();
        while at < batch.len {
            let kind = output[at] & 0x1f;
            tags.push(kind);
            match kind {
                3 => {
                    assert_eq!(&output[at + 1..at + 5], &2u32.to_le_bytes());
                    assert_eq!(&output[at + 13..at + 21], &45f64.to_le_bytes());
                    at += GNSS_EXTENDED_BYTES;
                }
                4 => {
                    assert_eq!(&output[at + 1..at + 5], &7u32.to_le_bytes());
                    assert_eq!(&output[at + 13..at + 17], &32.0f32.to_le_bytes());
                    assert_eq!(&output[at + 17..at + 21], &567u32.to_le_bytes());
                    at += TEMPERATURE_BYTES;
                }
                _ => panic!("unexpected record"),
            }
        }
        tags.sort_unstable();
        assert_eq!(tags, [3, 4]);
    }

    #[cfg(feature = "ble")]
    mod paused;
    #[cfg(feature = "ble")]
    pub(crate) use paused::pause_record;

    #[derive(Debug, PartialEq)]
    pub(crate) struct Decoded {
        pub source: usize,
        pub sequence: u32,
        pub time: u64,
        pub utc: Option<i64>,
        pub values: [u32; 6],
    }

    /// Independent peer-side decode of the documented v1/v2/v3 wire layouts.
    pub(crate) fn decode(bytes: &[u8], scales: [Option<[u32; 2]>; 2]) -> Vec<Decoded> {
        assert_eq!(bytes[0], 0xa5);
        assert_eq!(
            usize::from(u16::from_le_bytes(bytes[2..4].try_into().unwrap())),
            bytes.len() - 4
        );
        let timed = bytes[1] == 3;
        let mut pos = 4;
        let offset = if timed {
            pos += 8;
            i64::from_le_bytes(bytes[4..12].try_into().unwrap())
        } else {
            UTC_UNAVAILABLE
        };
        let mut previous = [None::<(u32, u64)>; 5];
        let mut result = Vec::new();
        while pos < bytes.len() {
            let tag = bytes[pos];
            let source = usize::from(tag & if timed { 0x1f } else { 0x7f }) - 1;
            assert!(source < 3);
            let delta = bytes[1] >= 2 && tag & DELTA != 0;
            let counts = timed && tag & COUNTS != 0;
            let (sequence, time) = if delta {
                let (sequence, time) = previous[source].unwrap();
                let time = time + u64::from(bytes[pos + 1]);
                pos += 2;
                (
                    sequence.wrapping_add(1),
                    if timed { time } else { u64::from(time as u32) },
                )
            } else {
                let sequence = u32::from_le_bytes(bytes[pos + 1..pos + 5].try_into().unwrap());
                let time = if timed {
                    u64::from_le_bytes(bytes[pos + 5..pos + 13].try_into().unwrap())
                } else {
                    u64::from(u32::from_le_bytes(
                        bytes[pos + 5..pos + 9].try_into().unwrap(),
                    ))
                };
                pos += if timed { 13 } else { 9 };
                (sequence, time)
            };
            previous[source] = Some((sequence, time));
            let mut values = [0; 6];
            if counts {
                assert!(source < 2);
                let scale = scales[source].unwrap().map(f32::from_bits);
                for (axis, value) in values.iter_mut().enumerate() {
                    let point = i16::from_le_bytes(bytes[pos..pos + 2].try_into().unwrap());
                    *value = (f32::from(point) * scale[axis / 3]).to_bits();
                    pos += 2;
                }
            } else {
                let words = if source == 2 { 5 } else { 6 };
                for value in &mut values[..words] {
                    *value = u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap());
                    pos += 4;
                }
            }
            result.push(Decoded {
                source,
                sequence,
                time,
                values,
                utc: (timed && offset != UTC_UNAVAILABLE && tag & NO_UTC == 0)
                    .then(|| i64::try_from(time).unwrap() + offset),
            });
        }
        assert_eq!(pos, bytes.len());
        result
    }

    #[test]
    fn packet_plan_uses_negotiated_capacity_and_retains_legacy_deadlines() {
        let scale = [0.125_f32.to_bits(), 0.25_f32.to_bits()];
        let (capture, _) = fixture([Some(scale); 2]);
        let plan = capture.batch_plan(Version::Timed, Some(240), 29);
        assert_eq!(plan.slots, 12);
        assert_eq!(plan.bytes, 211);
        assert!(plan.interval < Version::Timed.batch_interval());
        let plan = capture.batch_plan(Version::Gnss, Some(240), 29 + 29);
        assert_eq!(plan.slots, 10);
        assert_eq!(plan.bytes, 182);
        assert_eq!(plan.delay(plan.slots), Duration::ZERO);
        assert!(plan.delay(1) < plan.interval);
        let mut one_imu = config([None; 2], [Some(100_000), None], true);
        one_imu.gnss_rate_millihz = 0;
        let (capture, _) = Capture::new(one_imu).unwrap();
        let plan = capture.batch_plan(Version::Timed, Some(240), 29);
        assert_eq!(plan.slots, 7);
        assert_eq!(plan.bytes, 211);
        for (version, capacity) in [
            (Version::Fixed, Some(240)),
            (Version::Timed, None),
            (Version::Timed, Some(16)),
        ] {
            let plan = capture.batch_plan(version, capacity, 29);
            assert_eq!(plan.slots, BATCH);
            assert_eq!(plan.bytes, MAX_BYTES);
            assert_eq!(plan.interval, version.batch_interval());
        }
    }

    #[test]
    fn byte_budget_preserves_complete_fixes_and_unconsumed_credit() {
        let (mut capture, [mut primary, _, mut gnss]) = fixture([None; 2]);
        assert!(capture.enable_version(Version::Gnss).unwrap());
        primary.record(imu(0, 1, 10));
        gnss.record(fix(7));
        let mut bytes = [0; MAX_BYTES];
        let plan = BatchPlan {
            slots: BATCH,
            bytes: 85,
            interval: Duration::from_millis(50),
        };
        let batch = capture
            .take_bounded(&mut bytes, true, Version::Gnss, plan)
            .unwrap()
            .unwrap();
        assert_eq!(batch.len, 49);
        assert_eq!(bytes[12] & 0x1f, 1);
        assert_eq!(capture.owner.as_ref().unwrap().obligations().0, 1);
        assert_eq!(capture.ready_slots(), 2);
        let batch = capture
            .take_bounded(&mut bytes, true, Version::Gnss, plan)
            .unwrap()
            .unwrap();
        assert_eq!(batch.len, 81);
        assert_eq!(bytes[12], 3);
        assert_eq!(u32::from_le_bytes(bytes[13..17].try_into().unwrap()), 7);
        assert_eq!(capture.ready_slots(), 0);
    }

    #[test]
    fn protobuf_mixed_block_matches_standard_protobuf_peer() {
        let scale = [0.125_f32.to_bits(), 0.25_f32.to_bits()];
        let (mut capture, [mut primary, _, mut gnss]) = fixture([Some(scale), None]);
        let Measurement::Gnss(mut anchor) = fix(0) else {
            unreachable!()
        };
        anchor.receiver_utc_ms = Some(1_767_225_600_000);
        gnss.record(Measurement::Gnss(anchor));
        capture.enable_version(Version::Protobuf).unwrap();
        primary.record(imu(0, u64::from(u32::MAX), 10));
        let Measurement::Imu(_, mut raw) = imu(0, 0, 20) else {
            unreachable!()
        };
        raw.accel_mps2 = [-0.0, 0.1, 1.0];
        primary.record(Measurement::Imu(0, raw));
        primary.record(imu(0, 2, 30));
        let Measurement::Gnss(mut fix) = fix(7) else {
            unreachable!()
        };
        fix.timestamp_us += 123;
        fix.is_capture_time = true;
        fix.altitude_m = Some(-12.5);
        fix.velocity_ned_mps = Some([1.25, -2.5, 0.75]);
        fix.quality = Some(gnss::FixQuality {
            satellites_used: 8,
            horizontal_accuracy_m: 1.5,
            vertical_accuracy_m: 2.5,
            speed_accuracy_mps: 0.125,
            position_dop: None,
            satellites: None,
        });
        gnss.record(Measurement::Gnss(fix));
        let mut bytes = [0; MAX_BYTES];
        let batch = capture
            .take(&mut bytes, true, Version::Protobuf)
            .unwrap()
            .unwrap();
        // Generated independently with protoc's Python SensorBatch encoder,
        // concatenating the clock, GNSS and IMU1 fields in wire order.
        let expected = [
            34, 11, 9, 0, 168, 218, 118, 155, 1, 0, 0, 16, 0, 26, 70, 8, 7, 16, 172, 27, 25, 0, 0,
            0, 0, 0, 128, 70, 64, 33, 0, 0, 0, 0, 0, 0, 83, 192, 45, 0, 0, 0, 64, 48, 123, 56, 1,
            65, 0, 0, 0, 0, 0, 0, 41, 192, 74, 12, 0, 0, 160, 63, 0, 0, 32, 192, 0, 0, 64, 63, 85,
            0, 0, 192, 63, 93, 0, 0, 32, 64, 101, 0, 0, 0, 62, 10, 70, 8, 255, 255, 255, 255, 15,
            16, 10, 26, 2, 1, 2, 34, 2, 10, 10, 40, 2, 50, 24, 255, 255, 3, 0, 254, 255, 3, 1, 8,
            254, 255, 3, 255, 255, 3, 0, 254, 255, 3, 1, 8, 254, 255, 3, 58, 24, 0, 0, 0, 128, 205,
            204, 204, 61, 0, 0, 128, 63, 0, 0, 128, 190, 0, 0, 128, 63, 0, 254, 255, 69,
        ];
        assert_eq!(&bytes[4..batch.len], expected);
    }

    #[test]
    fn protobuf_temperature_shares_the_bounded_motion_and_gnss_batch() {
        let mut config = config([None; 2], [Some(100_000); 2], true);
        config.temperature_sources = [true; 2];
        let (mut capture, [mut primary, mut secondary, mut gnss]) = Capture::new(config).unwrap();
        let Measurement::Gnss(mut anchor) = fix(0) else {
            unreachable!()
        };
        anchor.receiver_utc_ms = Some(1_767_225_600_000);
        gnss.record(Measurement::Gnss(anchor));
        capture
            .enable_version_with_temperatures(Version::Protobuf, true)
            .unwrap();
        primary.record(Measurement::Temperature(
            0,
            imu::TemperatureReading {
                sequence: 7,
                timestamp_us: 1_234_567,
                temperature_c: Ok(32.0),
            },
        ));
        secondary.record(Measurement::Temperature(
            1,
            imu::TemperatureReading {
                sequence: 8,
                timestamp_us: 2_234_999,
                temperature_c: Err(imu::DeviceError::Io),
            },
        ));
        primary.record(imu(0, 91, 1240));
        gnss.record(fix(2));
        let mut bytes = [0; MAX_BYTES];
        let batch = capture
            .take(&mut bytes, true, Version::Protobuf)
            .unwrap()
            .unwrap();
        // Independent Python Protobuf fixture shared with the Swift receiver.
        let expected = [
            34, 11, 9, 0, 168, 218, 118, 155, 1, 0, 0, 16, 0, 50, 13, 8, 1, 16, 7, 24, 135, 173,
            75, 37, 0, 0, 0, 66, 50, 9, 8, 2, 16, 8, 24, 247, 180, 136, 1, 26, 32, 8, 2, 16, 232,
            7, 25, 0, 0, 0, 0, 0, 128, 70, 64, 33, 0, 0, 0, 0, 0, 0, 83, 192, 45, 0, 0, 0, 64, 48,
            0, 56, 0, 10, 33, 8, 91, 16, 216, 9, 40, 1, 58, 24, 0, 0, 128, 197, 0, 0, 0, 0, 0, 254,
            127, 69, 0, 0, 128, 190, 0, 0, 128, 63, 0, 254, 255, 69,
        ];
        assert_eq!(&bytes[4..batch.len], expected);
        assert_eq!(capture.ready_slots(), 0);
    }

    #[test]
    fn protobuf_overflow_reports_exact_missing_key_after_admitted_frames() {
        let (mut capture, [mut primary, _, _gnss]) = fixture([None; 2]);
        capture.enable_version(Version::Protobuf).unwrap();
        assert_eq!(capture.capacity(), 512);
        for sequence in 0..=512 {
            primary.record(imu(0, sequence, sequence * 10));
        }
        let mut bytes = [0; MAX_BYTES];
        loop {
            let batch = capture
                .take(&mut bytes, true, Version::Protobuf)
                .unwrap()
                .unwrap();
            if batch.terminal {
                // SensorBatch.overflow: source 1, first missing sequence 512.
                assert_eq!(
                    &bytes[..batch.len],
                    &[0xa5, 5, 7, 0, 0x2a, 5, 8, 1, 16, 0x80, 4]
                );
                break;
            }
        }
        capture.finish();
        assert!(capture.enable_version(Version::Protobuf).unwrap());
    }

    #[test]
    fn protobuf_frames_keep_the_pool_credit_until_the_record_fits() {
        let (mut capture, [mut primary, _, mut gnss]) = fixture([None; 2]);
        assert!(capture.enable_version(Version::Protobuf).unwrap());
        primary.record(imu(0, 1, 10));
        gnss.record(fix(7));
        let plan = BatchPlan {
            slots: BATCH,
            bytes: 45,
            interval: Duration::from_millis(50),
        };
        let mut bytes = [0; MAX_BYTES];
        let batch = capture
            .take_bounded(&mut bytes, true, Version::Protobuf, plan)
            .unwrap()
            .unwrap();
        assert_eq!(bytes[..2], [0xa5, 5]);
        assert_eq!(bytes[4], 0x0a); // SensorBatch.imu1, length-delimited
        assert!(batch.len <= plan.bytes);
        assert_eq!(capture.ready_slots(), 2);
        let batch = capture
            .take_bounded(&mut bytes, true, Version::Protobuf, plan)
            .unwrap()
            .unwrap();
        assert_eq!(bytes[4], 0x1a); // SensorBatch.gnss, length-delimited
        assert!(batch.len <= MAX_BYTES);
        assert_eq!(capture.ready_slots(), 0);
    }

    #[test]
    fn extended_fix_preserves_capture_time_and_receiver_estimates() {
        let (mut capture, [_, _, mut gnss]) = fixture([None; 2]);
        assert!(capture.enable_version(Version::Gnss).unwrap());
        assert_eq!(
            capture
                .take(&mut [0; MAX_BYTES], true, Version::Timed)
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        let Measurement::Gnss(mut fix) = fix(7) else {
            unreachable!()
        };
        fix.timestamp_us += 123;
        fix.is_capture_time = true;
        fix.altitude_m = Some(-12.5);
        fix.velocity_ned_mps = Some([1.25, -2.5, 0.75]);
        fix.quality = Some(gnss::FixQuality {
            satellites_used: 8,
            horizontal_accuracy_m: 1.5,
            vertical_accuracy_m: 2.5,
            speed_accuracy_mps: 0.125,
            position_dop: None,
            satellites: None,
        });
        gnss.record(Measurement::Gnss(fix));
        let mut bytes = [0; MAX_BYTES];
        let batch = capture
            .take(&mut bytes, true, Version::Gnss)
            .unwrap()
            .unwrap();
        assert_eq!(batch.len, 81);
        assert_eq!(&bytes[..4], &[0xa5, 4, 77, 0]);
        assert_eq!(bytes[12], 3);
        assert_eq!(u32::from_le_bytes(bytes[13..17].try_into().unwrap()), 7);
        assert_eq!(u64::from_le_bytes(bytes[17..25].try_into().unwrap()), 3500);
        let mut expected = Vec::new();
        expected.extend(fix.latitude_deg.to_le_bytes());
        expected.extend(fix.longitude_deg.to_le_bytes());
        expected.extend(fix.speed_mps.to_le_bytes());
        expected.extend(0xfc7bu32.to_le_bytes());
        expected.extend((-12.5f64).to_le_bytes());
        for value in [1.25f32, -2.5, 0.75, 1.5, 2.5, 0.125] {
            expected.extend(value.to_le_bytes());
        }
        assert_eq!(&bytes[25..81], expected);
        assert_eq!(capture.owner.as_ref().unwrap().obligations().0, 0);
    }

    #[test]
    fn extended_fix_with_only_one_free_slot_reports_loss_and_restarts_cleanly() {
        let (mut capture, [mut primary, _, mut gnss]) = fixture([None; 2]);
        assert!(capture.enable_version(Version::Gnss).unwrap());
        for sequence in 0..capture.capacity() as u64 - 1 {
            primary.record(imu(0, sequence, sequence * 10));
        }
        gnss.record(fix(9));
        let mut bytes = [0; MAX_BYTES];
        loop {
            let batch = capture
                .take(&mut bytes, true, Version::Gnss)
                .unwrap()
                .unwrap();
            if batch.terminal {
                assert_eq!(&bytes[..batch.len], &[0xa5, 4, 5, 0, 3, 9, 0, 0, 0]);
                break;
            }
            // All admitted complete records are IMU 0. No partial fix enters a frame.
            assert_eq!(bytes[12] & 0x1f, 1);
        }
        capture.finish();
        assert!(capture.enable_version(Version::Gnss).unwrap());
        gnss.record(fix(10));
        let batch = capture
            .take(&mut bytes, true, Version::Gnss)
            .unwrap()
            .unwrap();
        assert_eq!(batch.len, 81);
        assert_eq!(u32::from_le_bytes(bytes[13..17].try_into().unwrap()), 10);
        assert_eq!(u32::from_le_bytes(bytes[45..49].try_into().unwrap()), 0);
        assert!(bytes[49..81].iter().all(|&byte| byte == 0));
    }

    #[test]
    fn short_batches_keep_pool_credits_until_the_deadline() {
        let (mut capture, [_, _, mut gnss]) = fixture([None; 2]);
        capture.enable().unwrap();
        gnss.record(fix(1));
        let mut bytes = [0; MAX_BYTES];
        assert!(capture
            .take(&mut bytes, false, Version::Fixed)
            .unwrap()
            .is_none());
        assert_eq!(capture.owner.as_ref().unwrap().obligations().0, 1);
        let batch = capture
            .take(&mut bytes, true, Version::Fixed)
            .unwrap()
            .unwrap();
        assert_eq!(batch.len, 33);
        assert_eq!(decode(&bytes[..batch.len], [None; 2])[0].sequence, 1);
        assert_eq!(capture.owner.as_ref().unwrap().obligations().0, 0);
    }

    #[test]
    fn sensor_fault_and_other_sources_progress_past_an_unpublished_slot() {
        let (mut capture, [mut primary, _, mut gnss]) = fixture([None; 2]);
        capture.enable().unwrap();
        let (claimed, observed) = mpsc::channel();
        let (resume, released) = mpsc::channel();
        let epoch = primary.publisher.as_ref().unwrap().captured_epoch();
        let worker = thread::spawn(move || {
            primary
                .publisher
                .as_mut()
                .unwrap()
                .offer_with_hooks(epoch, Sample::from(imu(0, 1, 10)).record(), |stage| {
                    if stage == Stage::AfterSlotClaim {
                        claimed.send(()).unwrap();
                        released.recv().unwrap();
                    }
                })
                .unwrap();
        });
        observed.recv_timeout(Duration::from_secs(2)).unwrap();
        gnss.sensor_failed();
        gnss.record(fix(1));
        assert!(capture.failed());
        let mut bytes = [0; MAX_BYTES];
        let batch = capture
            .take(&mut bytes, true, Version::Fixed)
            .unwrap()
            .unwrap();
        assert_eq!(decode(&bytes[..batch.len], [None; 2])[0].source, 2);
        assert_eq!(capture.finish(), 2);
        assert!(capture.retirement_pending());
        let pending = capture.enable();
        resume.send(()).unwrap();
        worker.join().unwrap();
        assert_eq!(pending.unwrap_err().kind(), io::ErrorKind::NotConnected);
        assert!(!capture.retire());
        assert_eq!(
            capture.enable().unwrap_err().kind(),
            io::ErrorKind::NotConnected
        );
    }

    #[test]
    fn joined_owner_replacement_wakes_the_new_worker() {
        let (capture, [_, _, gnss]) = fixture([None; 2]);
        let mut previous = None;
        for _ in 0..2 {
            let shared = capture.shared.clone();
            let (registered, attached) = mpsc::channel();
            let (notified, observed) = mpsc::channel();
            let worker = thread::spawn(move || {
                shared.register_owner();
                registered.send(thread::current()).unwrap();
                let deadline = Instant::now() + Duration::from_secs(2);
                loop {
                    thread::park_timeout(deadline.saturating_duration_since(Instant::now()));
                    if shared.sensor_failed.swap(false, Ordering::AcqRel) {
                        notified.send(()).unwrap();
                        break;
                    }
                    if Instant::now() >= deadline {
                        break;
                    }
                }
            });
            let owner = attached.recv_timeout(Duration::from_secs(1)).unwrap();
            assert_ne!(previous, Some(owner.id()));
            assert_eq!(
                capture.shared.owner.get().unwrap().lock().unwrap().id(),
                owner.id()
            );
            gnss.sensor_failed();
            let result = observed.recv_timeout(Duration::from_secs(1));
            owner.unpark();
            worker.join().unwrap();
            assert_eq!(result, Ok(()));
            previous = Some(owner.id());
        }
    }

    #[test]
    fn paced_samples_and_skipped_fault_wake_keep_the_batch_and_fault() {
        let (mut capture, [_, _, mut gnss]) = fixture([None; 2]);
        capture.register_owner();
        capture.enable().unwrap();
        let shared = capture.shared.clone();
        let (finished, complete) = mpsc::channel();
        let owner = shared.owner.get().unwrap().lock().unwrap();
        let worker = thread::spawn(move || {
            gnss.sensor_failed();
            for sequence in 0..BATCH {
                gnss.record(fix(sequence as u64));
            }
            finished.send(()).unwrap();
            gnss
        });
        let result = complete.recv_timeout(Duration::from_secs(1));
        drop(owner);
        let _gnss = worker.join().unwrap();
        assert_eq!(result, Ok(()));
        assert!(capture.failed());
        assert!(!capture.take_ready());
        assert_eq!(capture.finish(), BATCH);
    }

    #[test]
    fn overflow_drains_admitted_records_and_retains_the_exact_terminal() {
        let (mut capture, [_, _, mut gnss]) = fixture([None; 2]);
        capture.enable().unwrap();
        for sequence in 0..=(pooled::CAPACITY + 1) {
            gnss.record(fix(sequence as u64));
        }
        let mut bytes = [0; MAX_BYTES];
        for first in (0..pooled::CAPACITY).step_by(BATCH) {
            let batch = capture
                .take(&mut bytes, false, Version::Fixed)
                .unwrap()
                .unwrap();
            assert!(!batch.terminal);
            assert_eq!(batch.len, 4 + BATCH * 29);
            assert_eq!(&bytes[5..9], &(first as u32).to_le_bytes());
        }
        for version in [Version::Compact, Version::Timed, Version::Fixed] {
            let failure = capture.take(&mut bytes, false, version).unwrap().unwrap();
            assert!(failure.terminal);
            if version == Version::Fixed {
                assert_eq!(&bytes[..failure.len], &[0xa5, 1, 0, 0]);
            } else {
                assert_eq!(
                    &bytes[..failure.len],
                    &[0xa5, version as u8, 5, 0, 3, 0, 2, 0, 0]
                );
            }
        }
        capture.finish();
        assert!(capture.enable().unwrap());
        assert!(capture
            .take(&mut bytes, true, Version::Fixed)
            .unwrap()
            .is_none());
    }

    #[test]
    fn reconnect_rejects_work_captured_in_the_previous_epoch() {
        let (mut capture, [_, _, mut gnss]) = fixture([None; 2]);
        capture.enable().unwrap();
        let old_epoch = gnss.publisher.as_ref().unwrap().captured_epoch();
        gnss.record(fix(1));
        assert_eq!(capture.finish(), 1);
        assert!(capture.enable().unwrap());
        let rejected = gnss
            .publisher
            .as_mut()
            .unwrap()
            .offer(old_epoch, Sample::from(fix(2)).record())
            .unwrap_err();
        assert_eq!(rejected.reason, pooled::Rejection::Closed);
        gnss.record(fix(3));
        let mut bytes = [0; MAX_BYTES];
        let batch = capture
            .take(&mut bytes, true, Version::Fixed)
            .unwrap()
            .unwrap();
        assert_eq!(decode(&bytes[..batch.len], [None; 2])[0].sequence, 3);
    }

    #[test]
    fn source_retirement_drains_records_then_reports_a_failed_export() {
        let (mut capture, [a, b, mut gnss]) = fixture([None; 2]);
        capture.enable().unwrap();
        gnss.record(fix(1));
        drop((a, b, gnss));
        let mut bytes = [0; MAX_BYTES];
        assert!(
            !capture
                .take(&mut bytes, false, Version::Timed)
                .unwrap()
                .unwrap()
                .terminal
        );
        assert_eq!(
            capture
                .take(&mut bytes, true, Version::Timed)
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::BrokenPipe
        );
        capture.finish();
        assert_eq!(
            capture.enable().err().unwrap().kind(),
            io::ErrorKind::NotConnected
        );
    }

    #[test]
    fn no_export_reservation_still_publishes_clock_and_faults() {
        let (mut capture, [_, _, mut gnss]) =
            Capture::new(config([None; 2], [None; 2], false)).unwrap();
        assert!(capture.owner.is_none());
        assert_eq!(capture.capacity(), 0);
        let view = capture.view();
        let Measurement::Gnss(mut point) = fix(1) else {
            unreachable!()
        };
        point.receiver_utc_ms = Some(1_767_225_600_000);
        gnss.record(Measurement::Gnss(point));
        assert_eq!(view.clock().unwrap().utc_ms(500), point.receiver_utc_ms);
        assert_eq!(
            capture.enable().unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        view.sensor_failed();
        assert!(capture.failed());
        assert_eq!(
            capture.enable().unwrap_err().kind(),
            io::ErrorKind::NotConnected
        );
    }

    #[test]
    fn all_wire_versions_preserve_source_order_wraps_gaps_and_scalar_bits() {
        let scale = [0.125_f32.to_bits(), 0.25_f32.to_bits()];
        let scales = [Some(scale), None];
        let origin = u64::from(u32::MAX) - 2;
        for version in [Version::Fixed, Version::Compact, Version::Timed] {
            let (mut capture, mut publishers) = fixture(scales);
            assert_eq!(capture.capacity(), pooled::CAPACITY);
            let Measurement::Gnss(mut anchor) = fix(0) else {
                unreachable!()
            };
            anchor.timestamp_us = (origin + 3) * 1_000;
            anchor.receiver_utc_ms = Some(1_767_225_600_000);
            publishers[2].record(Measurement::Gnss(anchor));
            capture.enable().unwrap();
            let mut expected: [Vec<Decoded>; 3] = std::array::from_fn(|_| Vec::new());
            for (sequence, elapsed) in [(u32::MAX, 0), (0, 9), (2, 300)] {
                for source in (0..3).rev() {
                    let time = origin + elapsed + source as u64;
                    let measurement = if source < 2 {
                        let mut value = imu(source, u64::from(sequence), time);
                        if let Measurement::Imu(1, point) = &mut value {
                            point.accel_mps2 = [-0.0, f32::from_bits(0x7fc01234), 0.1];
                        }
                        value
                    } else {
                        let Measurement::Gnss(mut point) = fix(0) else {
                            unreachable!()
                        };
                        point.timestamp_us = time * 1_000;
                        point.sequence = u64::from(sequence);
                        Measurement::Gnss(point)
                    };
                    let sample = Sample::from(measurement);
                    publishers[source].record(measurement);
                    expected[source].push(Decoded {
                        source,
                        sequence,
                        time: if version == Version::Timed {
                            time
                        } else {
                            u64::from(time as u32)
                        },
                        utc: (version == Version::Timed && time >= origin + 3)
                            .then(|| 1_767_225_600_000 + time as i64 - (origin + 3) as i64),
                        values: sample.values,
                    });
                }
            }
            let mut bytes = [0; MAX_BYTES];
            let batch = capture.take(&mut bytes, true, version).unwrap().unwrap();
            let mut actual: [Vec<Decoded>; 3] = std::array::from_fn(|_| Vec::new());
            for record in decode(&bytes[..batch.len], scales) {
                actual[record.source].push(record);
            }
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn counts_are_bit_exact_or_keep_float_records() {
        let scale = [f32::to_bits(0.125), f32::to_bits(0.25)];
        let mut payload = [0; 24];
        for (axis, slot) in payload.chunks_exact_mut(4).enumerate() {
            let value = f32::from(i16::MIN) * f32::from_bits(scale[axis / 3]);
            slot.copy_from_slice(&value.to_le_bytes());
        }
        assert_eq!(
            encode_counts(&payload, scale),
            Some([0, 128].repeat(6).try_into().unwrap())
        );
        payload[..4].copy_from_slice(&0.1_f32.to_le_bytes());
        assert_eq!(encode_counts(&payload, scale), None);
    }

    #[test]
    #[should_panic(expected = "capture supports only IMU lanes 0 and 1")]
    fn oversized_source_ordinal_cannot_alias_a_configured_lane() {
        let (_, [mut primary, _, _]) = fixture([None; 2]);
        primary.record(imu(256, 1, 10));
    }

    #[test]
    #[should_panic(expected = "capture source mismatch")]
    fn publisher_rejects_a_measurement_from_another_source() {
        let (_, [mut primary, _, _]) = fixture([None; 2]);
        primary.record(fix(0));
    }

    #[test]
    #[should_panic(expected = "capture supports only IMU lanes 0 and 1")]
    fn third_imu_cannot_alias_the_gnss_protocol_lane() {
        let (_, [_, _, mut gnss]) = fixture([None; 2]);
        gnss.record(imu(2, 1, 10));
    }
}
