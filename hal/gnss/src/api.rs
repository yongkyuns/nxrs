//! GNSS report contract; no receiver protocol, OS, or runtime ownership.
#![forbid(unsafe_code)]

/// Failures reported by this capability's providers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceError {
    /// The requested device or operation is unsupported by the selected profile.
    Unsupported,
    /// The resource is already acquired or an incompatible operation is active.
    Busy,
    /// The operation or source progress exceeded its allowed deadline.
    Timeout,
    /// No new navigation report arrived within the configured cadence.
    ReportTimeout,
    /// The device or bounded storage cannot accept additional data.
    Full,
    /// Native device access or cleanup failed.
    Io,
    /// The device returned invalid data or the requested settings are invalid.
    InvalidData,
}

/// One valid navigation solution from the receiver.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GnssFix {
    /// Sequence within the fix stream.
    pub sequence: u64,
    /// Microseconds on the monotonic device clock shared with other streams.
    pub timestamp_us: u64,
    /// True when aligned to the solution epoch. Otherwise this is UART reception time.
    pub is_capture_time: bool,
    /// Unix milliseconds at the solution epoch, when validated by the receiver.
    pub receiver_utc_ms: Option<i64>,
    /// WGS84 geodetic coordinates. Local map projection belongs to navigation.
    pub latitude_deg: f64,
    /// WGS84 longitude in degrees.
    pub longitude_deg: f64,
    /// WGS84 ellipsoid altitude in metres, absent without a valid 3D solution.
    /// Mean-sea-level height is not interchangeable with this value.
    pub altitude_m: Option<f64>,
    /// North, east and down velocity in metres per second, when available.
    /// Positive down means descending; do not infer it from ground speed.
    pub velocity_ned_mps: Option<[f32; 3]>,
    /// Ground speed in metres per second.
    pub speed_mps: f32,
    /// Movement course, absent when the receiver cannot determine it.
    pub course_rad: Option<f32>,
    /// Receiver-provided accuracy and satellite data when available.
    pub quality: Option<FixQuality>,
}

/// Resolved receiver UTC, independent of a usable position fix.
///
/// This is time at the receiver's solution epoch, not at callback delivery.
/// Valid receiver time can come from retained state or host aiding. The caller
/// must establish time-source provenance before using it for synchronization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeReport {
    /// Whole Unix seconds, rounded down before the normalized fraction.
    pub unix_seconds: i64,
    /// Fraction of the second, in 0..1_000_000_000.
    pub nanoseconds: u32,
    /// Receiver accuracy estimate in nanoseconds, not a guaranteed error bound.
    /// It excludes transport, buffering and local timestamp uncertainty.
    pub time_accuracy_ns: u32,
    /// Association with a qualified whole-second pulse, when available.
    pub pps: Option<PpsTime>,
}

/// UTC label and device-clock timestamp of one matched GNSS pulse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PpsTime {
    /// Unix whole-second UTC label associated with the pulse.
    pub unix_seconds: i64,
    /// Microseconds on the same monotonic device clock as the sensor streams.
    pub timestamp_us: u64,
}

/// Receiver estimates and satellite usage at the solution epoch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FixQuality {
    /// Number of satellites used by the receiver for this solution.
    pub satellites_used: u8,
    /// Receiver-estimated horizontal accuracy in metres.
    pub horizontal_accuracy_m: f32,
    /// Receiver-estimated vertical accuracy in metres.
    pub vertical_accuracy_m: f32,
    /// Receiver-estimated speed accuracy in metres per second.
    pub speed_accuracy_mps: f32,
    /// Position dilution of precision (PDOP), a dimensionless factor.
    pub position_dop: Option<f32>,
    /// Most recently available satellite status.
    pub satellites: Option<SatelliteStatus>,
}

/// Summary of a recent satellite report.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SatelliteStatus {
    /// Satellites the receiver reports as visible or tracked.
    pub visible: u8,
    /// Satellites with a synchronized code or carrier lock.
    pub tracked: u8,
    /// Mean C/N₀ for tracked satellites with a reading, rounded to whole dB-Hz.
    pub mean_cn0_db_hz: Option<u8>,
    /// Milliseconds from the satellite report's receiver epoch to this fix.
    pub age_ms: u32,
}

/// Navigation satellite system represented in a receiver report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Constellation {
    /// United States GPS.
    Gps,
    /// European Galileo.
    Galileo,
    /// Chinese BeiDou.
    Beidou,
    /// Russian GLONASS.
    Glonass,
    /// Satellite-based augmentation system.
    Sbas,
    /// Japanese QZSS.
    Qzss,
    /// Indian NavIC.
    Navic,
    /// Other or unrecognized system.
    #[default]
    Other,
}

/// Signal observation for one satellite.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SatelliteSignal {
    /// Navigation system that identifies the satellite.
    pub constellation: Constellation,
    /// Satellite identifier within its constellation.
    pub id: u8,
    /// Carrier-to-noise-density ratio in whole dB-Hz.
    pub cn0_db_hz: u8,
}

/// Low-rate receiver report independent of position fixes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SatelliteReport {
    /// Number of visible or tracked satellites reported by the receiver.
    pub visible: u8,
    /// Number of satellites with synchronized code or carrier lock.
    pub tracked: u8,
    /// Mean carrier-to-noise-density ratio in whole dB-Hz, when reported.
    pub mean_cn0_db_hz: Option<u8>,
    /// Nominal receiver report spacing. Zero means unknown.
    pub interval_ms: u32,
    /// Total number with measured signal strength, before limiting the list.
    pub measured: u8,
    signals: [SatelliteSignal; 24],
    len: u8,
}

impl SatelliteReport {
    /// Construct a bounded satellite report, retaining at most the supported number of signal
    /// entries.
    pub fn new(
        visible: u8,
        tracked: u8,
        mean_cn0_db_hz: Option<u8>,
        interval_ms: u32,
        measured: u8,
        signals: impl IntoIterator<Item = SatelliteSignal>,
    ) -> Self {
        let mut report = Self {
            visible,
            tracked,
            mean_cn0_db_hz,
            interval_ms,
            measured,
            signals: [SatelliteSignal::default(); 24],
            len: 0,
        };
        for (slot, signal) in report.signals.iter_mut().zip(signals) {
            *slot = signal;
            report.len += 1;
        }
        report
    }

    /// Up to 24 strongest signals with a reported C/N₀.
    pub fn signals(&self) -> &[SatelliteSignal] {
        &self.signals[..usize::from(self.len)]
    }
}

/// Normalized task-context delivery. Faults also remain observable through join().
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    /// A valid navigation fix at a receiver solution epoch.
    Fix(GnssFix),
    /// The receiver has no current solution; acquisition continues normally.
    NoFix,
    /// A validated time report, which may arrive independently of position.
    Time(TimeReport),
    /// A satellite observation report.
    Satellites(SatelliteReport),
    /// Recoverable rejected wire frame; parsing continues at the next frame.
    InvalidFrame,
    /// A retained aiding result is ready. Reconcile the session's aiding handle.
    AidingReady,
    /// Terminal acquisition failure retained by the session.
    Failed(DeviceError),
}

/// An active receiver stream lifetime. The provider
/// owns execution; this trait does not prescribe a thread or executor.
/// Request cancellation, then explicitly join.
/// Drop requests cancellation without blocking; the worker retains resources.
pub trait Session {
    /// Take this session's exclusive aiding client, if supported. Returned at
    /// most once. Closing the session retires the client without affecting a
    /// replacement session's requests.
    #[cfg(not(target_os = "none"))]
    fn aiding(&mut self) -> Option<crate::AidingHandle> {
        None
    }
    /// Request cancellation and wake the receiver worker.
    fn request_stop(&mut self) -> Result<(), DeviceError>;
    /// Request stop and wait for retirement. Returns the retained worker error.
    /// If cancellation cannot wake an active worker, returns `Io` and retains
    /// the handle for retry.
    fn join(&mut self) -> Result<(), DeviceError>;
    /// Report whether the worker has finished. Call `join` to reclaim it.
    fn is_finished(&self) -> bool;
    /// Events rejected because the destination was full, saturated at u32::MAX.
    fn dropped(&self) -> u32;
}

/// A permanent configured receiver, separate from an active acquisition session.
pub trait Device: Sealed + Sync {
    /// Return the canonical profile device ID.
    fn id(&self) -> &'static str;
    /// Acquire the receiver and deliver events in task context.
    /// A full destination can lose events; inspect [`Session::dropped`].
    /// A closed destination ends acquisition.
    ///
    /// # Errors
    ///
    /// Returns `Unsupported` if the receiver is unavailable, `Busy` if already
    /// acquired, or a typed setup failure.
    fn open<S: FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static>(
        &'static self,
        sink: S,
    ) -> Result<impl Session + Send + 'static, DeviceError>;
}
pub trait Sealed {}
