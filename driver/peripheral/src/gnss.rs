//! Synchronous GNSS receiver protocol, without acquisition or host timestamps.
use std::time::{Duration, Instant};

pub mod aiding;

/// Accuracy estimates and satellite usage at the solution epoch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FixQuality {
    /// Number of satellites used for the solution.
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

/// Summary of a receiver's recent satellite report.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SatelliteStatus {
    /// Satellites the receiver reports as visible or tracked.
    pub visible: u8,
    /// Satellites with a synchronized code or carrier lock.
    pub tracked: u8,
    /// Mean carrier-to-noise density, rounded to whole dB-Hz.
    pub mean_cn0_db_hz: Option<u8>,
    /// Milliseconds from the satellite report's receiver epoch to this fix.
    pub age_ms: u32,
}

/// Satellite navigation system reported by the receiver.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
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
    /// Other or unrecognized navigation system.
    #[default]
    Other,
}

/// Signal observation for one satellite.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SatelliteSignal {
    /// Navigation system identifying the satellite.
    pub constellation: Constellation,
    /// Satellite number within the navigation system.
    pub id: u8,
    /// Carrier-to-noise-density ratio in whole dB-Hz.
    pub cn0_db_hz: u8,
}

/// A receiver's satellite status report and borrowed signal entries.
pub struct SatelliteReport<'a> {
    /// Aggregate satellite status.
    pub status: SatelliteStatus,
    /// Nominal report interval in milliseconds.
    pub interval_ms: u32,
    /// Number of measured satellite signals before limiting the list.
    pub measured: u8,
    /// Signal observations available within the receiver's storage bound.
    pub signals: &'a [SatelliteSignal],
}

/// Failures and fix validity outcomes of receiver operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Transport I/O failed.
    Io,
    /// A receiver operation exceeded its deadline.
    Timeout,
    /// The frame or receiver response is invalid.
    InvalidData,
    /// The receiver did not produce a usable fix.
    NoFix,
}

/// A receiver navigation measurement before HAL timestamping and delivery.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Measurement {
    /// Receiver epoch in milliseconds; used to suppress repeated navigation reports.
    pub epoch_ms: u64,
    /// Unix milliseconds from the receiver when its UTC date and time are valid.
    pub receiver_utc_ms: Option<i64>,
    /// WGS84 latitude in decimal degrees.
    pub latitude_deg: f64,
    /// WGS84 longitude in decimal degrees.
    pub longitude_deg: f64,
    /// WGS84 ellipsoid altitude in metres, absent without a valid 3D solution.
    pub altitude_m: Option<f64>,
    /// North, east and down velocity in metres per second, when available.
    pub velocity_ned_mps: Option<[f32; 3]>,
    /// Ground speed in metres per second.
    pub speed_mps: f32,
    /// Movement course in radians, when valid.
    pub course_rad: Option<f32>,
    /// Receiver-estimated solution quality, when available.
    pub quality: Option<FixQuality>,
}

/// Receiver-reported UTC, independent of position validity.
///
/// This has no host time association and does not establish an independently
/// verified clock source; receiver time can also come from aiding or holdover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeReport {
    /// Receiver epoch in milliseconds; used to suppress repeated time reports.
    pub epoch_ms: u64,
    /// Whole Unix seconds, rounded down. Leap seconds are not represented.
    pub unix_seconds: i64,
    /// Nanoseconds after `unix_seconds`, always less than one billion.
    pub nanoseconds: u32,
    /// Receiver accuracy estimate in nanoseconds, not an absolute error bound.
    pub time_accuracy_ns: u32,
}

/// Time of week of the next pulse. The receiver can use either time grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimePulse {
    /// Pulse identified by GPS time-of-week in milliseconds.
    Gps(u32),
    /// Pulse identified by UTC time-of-week in milliseconds.
    Utc(u32),
}

/// Decoded report or progress event from the receiver.
pub enum Report<'a> {
    /// A usable navigation fix.
    Fix(Measurement),
    /// A valid navigation epoch with no usable position solution.
    NoFix {
        /// Receiver solution epoch in milliseconds, used to detect a new no-fix report.
        epoch_ms: u64,
    },
    /// Validated receiver time observation.
    Time(TimeReport),
    /// A checked report, available while searching for a fix as well.
    Satellites(SatelliteReport<'a>),
    /// None invalidates the timing association, for example on loss of lock.
    Pulse(Option<TimePulse>),
}

/// Bounded, synchronous operations on an already opened byte stream.
/// Failed configuration must retain enough state for `restore` to roll back.
pub trait Receiver {
    /// Wrap period of the receiver's navigation epoch in milliseconds, if
    /// defined by the protocol. Wrapped epochs are in `0..period` and may
    /// change time basis before the first valid fix or resolved UTC. Otherwise
    /// the receiver reports increasing epochs within a configured session.
    const EPOCH_PERIOD_MS: Option<u64> = None;

    /// Factory UART speed, when the receiver supports RAM-only link changes.
    fn uart_bootstrap_baud(&self) -> Option<u32> {
        None
    }
    /// Read the receiver's current UART speed over the open link.
    fn query_uart_baud(&mut self, _: Instant) -> Result<u32, Error> {
        Err(Error::InvalidData)
    }
    /// Send a volatile baud change. The caller drains and switches its local
    /// UART, then verifies the receiver at the new speed.
    fn request_uart_baud(&mut self, _: u32, _: Instant) -> Result<(), Error> {
        Err(Error::InvalidData)
    }
    /// Report which aiding inputs this receiver can admit.
    fn aiding_capabilities(&self) -> aiding::Capabilities {
        aiding::Capabilities::default()
    }
    /// Admit one hint without waiting for the transport. `now_us` uses the
    /// same caller-supplied monotonic clock as the hint's observation.
    fn begin_aiding(
        &mut self,
        _: aiding::Aid,
        _: u64,
        _: Instant,
    ) -> Result<(), aiding::SubmitError> {
        Err(aiding::SubmitError::Unsupported)
    }
    /// Admit one complete artifact using the same operation as seed aiding.
    /// Validate all contents before the first write. `time` is a fresh estimate
    /// in the caller's monotonic domain, including for stored predictive data.
    fn begin_artifact(
        &mut self,
        _: aiding::Artifact,
        _: aiding::TimeAid,
        _: u64,
        _: Instant,
    ) -> Result<(), aiding::SubmitError> {
        Err(aiding::SubmitError::Unsupported)
    }
    /// At most one bounded write; incoming replies are demultiplexed by
    /// read_available. Complete is returned once. No nested receive/wait loop.
    /// The receiver owns its admitted deadline: at or after it, return a
    /// completion or an error for an unsafe partial frame. Earlier write
    /// deadlines use WritingUntil; pacing without write interest uses WaitingUntil.
    fn advance_aiding(&mut self, _: Instant, _: u64) -> Result<aiding::Progress, Error> {
        Ok(aiding::Progress::Idle)
    }
    /// Retire the operation. An incomplete frame that cannot be safely
    /// completed is a transport error, not an ordinary aiding rejection.
    fn cancel_aiding(&mut self) -> Result<(), Error> {
        Ok(())
    }
    /// Configure streaming and return the verified, nonzero navigation report
    /// interval, including reports with no position fix.
    fn configure(&mut self, deadline: Instant) -> Result<Duration, Error>;
    /// Enable receiver time-pulse reporting, if supported, before the deadline.
    fn enable_time_pulse(&mut self, _: Instant) -> Result<(), Error> {
        Err(Error::InvalidData)
    }
    /// Restore the receiver's original configuration before the deadline.
    fn restore(&mut self, deadline: Instant) -> Result<(), Error>;
    /// Read at most one bounded chunk. Invalid frames are recoverable events;
    /// transport failures terminate the call. Report::NoFix is valid progress.
    fn read_available(&mut self, emit: impl FnMut(Result<Report<'_>, Error>)) -> Result<(), Error>;
}
