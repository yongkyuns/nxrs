//! One ordered IMU stream and receiver fixes adapted to the navigation filter.
//!
//! This synchronous owner uses bounded input storage without allocating or
//! starting another thread. Each physical IMU needs its own instance: its
//! learned corrections and mounting must never be reused for another sensor.
//! Callers retain source freshness and select an
//! output only when it is usable and both alignment criteria are satisfied.

use gnss::GnssFix;
use imu::ImuSample;
use sensor_fusion::navigation::geodetic::{self, Ned, Sensor};
use sensor_fusion::{Config, FusionState, RuntimeError, SensorFusion, VelocityMode};
use stack_algebra::robotics::Vector3;
use stack_algebra::Vector;

/// Last reported input problem. Successful inputs do not erase this history;
/// current usability is reported separately from this retained diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EstimatorIssue {
    /// The IMU observation lacks a qualified capture timestamp.
    ImuCaptureTimeUnavailable,
    /// The IMU measurement is invalid.
    InvalidImu,
    /// The IMU observation arrived out of chronological order.
    ImuOutOfOrder,
    /// IMU stream continuity was broken.
    ImuDiscontinuity,
    /// The GNSS solution lacks a usable capture timestamp.
    GnssCaptureTimeUnavailable,
    /// The GNSS solution has no valid ellipsoid altitude.
    GnssAltitudeUnavailable,
    /// The GNSS solution has no usable three-dimensional velocity.
    GnssVelocityUnavailable,
    /// GNSS accuracy information is missing or unusable.
    GnssAccuracyUnavailable,
    /// The GNSS measurement is invalid.
    InvalidGnss,
    /// The GNSS solution arrived out of chronological order.
    GnssOutOfOrder,
    /// The GNSS solution is too late for the retained filter history.
    GnssTooLate,
    /// The bounded pending GNSS buffer is full.
    GnssBufferFull,
    /// The numerical estimator returned a runtime error.
    Filter(RuntimeError),
    /// An acquisition source reported terminal failure.
    SourceFailed,
}

/// Nominal solution at the processed physical epoch, including buffering lag.
///
/// Position and velocity refer to this IMU's origin, not the antenna or rear
/// axle. NED is north/east/down at the reported geodetic position, so separately
/// initialized instances do not expose incompatible local position anchors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Solution {
    /// Estimated solution epoch on the shared monotonic clock, in microseconds.
    pub timestamp_us: u64,
    /// WGS84 latitude in decimal degrees.
    pub latitude_deg: f64,
    /// WGS84 longitude in decimal degrees.
    pub longitude_deg: f64,
    /// WGS84 ellipsoid altitude, metres.
    pub altitude_m: f64,
    /// North, east and down velocity in metres per second.
    pub velocity_ned_mps: [f32; 3],
    /// Scalar-first Hamilton quaternion rotating car forward/right/down to NED.
    pub car_to_ned_wxyz: [f32; 4],
}

/// State of one estimator. A nominal solution may exist during alignment or
/// after uncertainty becomes unacceptable; check the explicit readiness fields.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NavState {
    /// Latest filter solution, when available.
    pub solution: Option<Solution>,
    /// Current fusion initialization and operating state.
    pub state: FusionState,
    /// Whether the navigation output currently satisfies the filter usability checks.
    pub navigation_usable: bool,
    /// Whether roll and pitch initialization is ready.
    pub tilt_ready: bool,
    /// Whether heading alignment is ready.
    pub yaw_ready: bool,
    /// Latest IMU sequence accepted for preprocessing.
    pub imu_sequence: u64,
    /// Latest GNSS sequence accepted for preprocessing.
    pub gnss_sequence: u64,
    /// Count of detected IMU continuity resets.
    pub imu_discontinuities: u64,
    /// Number of IMU observations rejected by the estimator.
    pub rejected_imu: u64,
    /// Number of GNSS observations rejected by the estimator.
    pub rejected_gnss: u64,
    /// Most recently retained estimator issue, when present.
    pub issue: Option<EstimatorIssue>,
}

#[derive(Clone, Copy)]
struct ImuStamp {
    sequence: u64,
    timestamp_us: u64,
    interval_us: u32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ReceiverFix {
    sequence: u64,
    timestamp_us: u64,
    #[cfg(feature = "probe")]
    submitted_us: u64,
    is_capture_time: bool,
    latitude_deg: f64,
    longitude_deg: f64,
    altitude_m: Option<f64>,
    velocity_ned_mps: Option<[f32; 3]>,
    accuracy: Option<Accuracy>,
}

#[derive(Clone, Copy, Debug)]
struct Accuracy {
    horizontal: f32,
    vertical: f32,
    speed: f32,
}

const IMU_FIFO_SAMPLES: usize = 5;
const GNSS_FIFO_SAMPLES: usize = 3;

/// Retain the five newest IMU endpoints while receiver packets arrive.
/// Receiver fixes are much less frequent, but can arrive before the first
/// IMU or during a stall. Retain at most three pending fixes in capture order.
#[derive(Default)]
struct TimestampFifo {
    imu: [Option<ImuSample>; IMU_FIFO_SAMPLES],
    imu_next: usize,
    gnss: [Option<ReceiverFix>; GNSS_FIFO_SAMPLES],
    released_imu_us: Option<u64>,
}

impl TimestampFifo {
    fn push_imu(&mut self, sample: ImuSample) -> Option<ImuSample> {
        let oldest = self.imu[self.imu_next].replace(sample);
        self.imu_next = (self.imu_next + 1) % IMU_FIFO_SAMPLES;
        oldest
    }

    fn push_gnss(&mut self, fix: ReceiverFix) -> Result<(), EstimatorIssue> {
        if self
            .released_imu_us
            .is_some_and(|epoch| fix.timestamp_us <= epoch)
        {
            return Err(EstimatorIssue::GnssTooLate);
        }
        let slot = self
            .gnss
            .iter_mut()
            .find(|slot| slot.is_none())
            .ok_or(EstimatorIssue::GnssBufferFull)?;
        *slot = Some(fix);
        Ok(())
    }

    fn pop_gnss_through(&mut self, epoch_us: u64) -> Option<ReceiverFix> {
        let fix = self.gnss[0].filter(|fix| fix.timestamp_us <= epoch_us)?;
        self.gnss.rotate_left(1);
        self.gnss[GNSS_FIFO_SAMPLES - 1] = None;
        Some(fix)
    }
}

impl From<GnssFix> for ReceiverFix {
    fn from(fix: GnssFix) -> Self {
        Self {
            sequence: fix.sequence,
            timestamp_us: fix.timestamp_us,
            #[cfg(feature = "probe")]
            submitted_us: gnss::monotonic_us(),
            is_capture_time: fix.is_capture_time,
            latitude_deg: fix.latitude_deg,
            longitude_deg: fix.longitude_deg,
            altitude_m: fix.altitude_m,
            velocity_ned_mps: fix.velocity_ned_mps,
            accuracy: fix.quality.map(|quality| Accuracy {
                horizontal: quality.horizontal_accuracy_m,
                vertical: quality.vertical_accuracy_m,
                speed: quality.speed_accuracy_mps,
            }),
        }
    }
}

#[cfg(feature = "probe")]
impl ReceiverFix {
    pub(crate) fn delivery_times(self) -> Option<(u64, u64)> {
        self.is_capture_time
            .then_some((self.timestamp_us, self.submitted_us))
    }
}

/// Portable, synchronous owner of one sensor's complete estimator state.
///
/// Inputs must preserve every physical IMU sample and its acquisition epoch.
/// Latest-value observations and reception timestamps do not meet this contract.
/// Construction and resets reuse fixed storage; the owner's task still needs
/// the complete filter's qualified numerical and initialization stack budget.
pub struct Estimator {
    fusion: SensorFusion,
    inputs: TimestampFifo,
    last_imu: Option<ImuStamp>,
    last_gnss: Option<(u64, u64)>,
    imu_discontinuities: u64,
    rejected_imu: u64,
    rejected_gnss: u64,
    issue: Option<EstimatorIssue>,
    interrupted: bool,
    failed: bool,
    revision: u32,
}

impl Estimator {
    /// The adapter always disables the library's delivery holdback and
    /// retains five IMU samples in the firmware instead.
    pub fn new(mut config: Config) -> Result<Self, RuntimeError> {
        if !config.timing.buffer_latency_s.is_finite() || config.timing.buffer_latency_s < 0.0 {
            return Err(RuntimeError::InvalidConfiguration);
        }
        // The firmware owns the holdback. SensorFusion consumes the already
        // ordered stream with no additional delivery buffering.
        config.timing.buffer_latency_s = 0.0;
        Ok(Self {
            fusion: SensorFusion::with_config(config)?,
            inputs: TimestampFifo::default(),
            last_imu: None,
            last_gnss: None,
            imu_discontinuities: 0,
            rejected_imu: 0,
            rejected_gnss: 0,
            issue: None,
            interrupted: false,
            failed: false,
            revision: 0,
        })
    }

    /// History identity for invalidating queued outputs after replacement.
    /// Compare for equality; this wrapping value is not a lifetime reset count.
    pub const fn revision(&self) -> u32 {
        self.revision
    }

    /// Start a new acquisition lifetime without transferring old calibration.
    /// Lifetime counters remain available; sequence numbers may restart.
    pub fn reset(&mut self) {
        if self.last_imu.is_some() && !self.interrupted {
            self.imu_discontinuities = self.imu_discontinuities.saturating_add(1);
        }
        self.clear_filter();
        self.last_imu = None;
        self.last_gnss = None;
        self.issue = None;
        self.interrupted = false;
        self.failed = false;
    }

    /// Retire a failed source. Subsequent inputs cannot revive it; its owner
    /// must start a new acquisition lifetime and call [`Self::reset`].
    pub fn fail(&mut self) {
        self.interrupt(EstimatorIssue::SourceFailed);
        self.failed = true;
    }

    /// Returns true only when a new captured sample is retained for processing.
    /// A missing physical sample restarts this instance, even below the core's gap limit.
    pub fn on_imu(&mut self, sample: ImuSample) -> bool {
        if self.failed {
            return self.reject_imu(EstimatorIssue::SourceFailed);
        }
        if self.last_imu.is_some_and(|last| {
            sample.sequence <= last.sequence
                || (sample.is_capture_time && sample.timestamp_us <= last.timestamp_us)
        }) {
            // A late duplicate does not erase a newer valid trajectory. If a
            // real subsequent sample is now missing, its sequence reveals that.
            return self.reject_imu(EstimatorIssue::ImuOutOfOrder);
        }
        let problem = if !sample.is_capture_time {
            Some(EstimatorIssue::ImuCaptureTimeUnavailable)
        } else if sample.sample_interval_us == 0
            || !sample
                .accel_mps2
                .iter()
                .chain(sample.gyro_rps.iter())
                .all(|value| value.is_finite())
        {
            Some(EstimatorIssue::InvalidImu)
        } else {
            None
        };
        if let Some(problem) = problem {
            // A repeated invalid packet contributes no physical interval. Keep
            // the new GNSS seed while this source is already interrupted.
            if !self.interrupted {
                self.interrupt(problem);
            }
            return self.reject_imu(problem);
        }
        if !self.interrupted
            && self.last_imu.is_some_and(|last| {
                last.sequence.checked_add(1) != Some(sample.sequence)
                    || sample.sample_interval_us != last.interval_us
                    || (sample.timestamp_us - last.timestamp_us) as f64 * 1e-6
                        > f64::from(self.fusion.config().filter.max_interval_s)
            })
        {
            self.interrupt(EstimatorIssue::ImuDiscontinuity);
        }
        if self
            .inputs
            .push_imu(sample)
            .is_some_and(|oldest| !self.release_imu(oldest))
        {
            return false;
        }
        self.last_imu = Some(ImuStamp {
            sequence: sample.sequence,
            timestamp_us: sample.timestamp_us,
            interval_us: sample.sample_interval_us,
        });
        self.interrupted = false;
        true
    }

    fn release_imu(&mut self, sample: ImuSample) -> bool {
        // A GNSS fix at the endpoint is supplied before its IMU interval so
        // SensorFusion can predict to that endpoint and then correct there.
        while let Some(fix) = self.inputs.pop_gnss_through(sample.timestamp_us) {
            if !self.release_gnss(fix) {
                return false;
            }
        }
        let result = self.fusion.ingest_imu(sensor_fusion::ImuSample {
            t_s: sample.timestamp_us as f64 * 1e-6,
            gyro_radps: Vector3::<Sensor>::from_array(sample.gyro_rps),
            accel_mps2: Vector3::<Sensor>::from_array(sample.accel_mps2),
        });
        if let Err(error) = result {
            let problem = EstimatorIssue::Filter(error);
            // Once an interval cannot be processed, dropping it and continuing
            // would invent a measurement spanning that missing interval.
            self.interrupt(problem);
            return self.reject_imu(problem);
        }
        self.inputs.released_imu_us = Some(sample.timestamp_us);
        true
    }

    /// Returns true for a valid captured 3D receiver fix admitted to the
    /// timestamp queue. Late fixes leave the inertial trajectory intact.
    pub fn on_gnss(&mut self, fix: GnssFix) -> bool {
        self.on_receiver_fix(fix.into())
    }

    pub(crate) fn on_receiver_fix(&mut self, fix: ReceiverFix) -> bool {
        if self.failed {
            return self.reject_gnss(EstimatorIssue::SourceFailed);
        }
        if self.last_gnss.is_some_and(|(sequence, timestamp)| {
            fix.sequence <= sequence || fix.timestamp_us <= timestamp
        }) {
            return self.reject_gnss(EstimatorIssue::GnssOutOfOrder);
        }
        if let Err(problem) = receiver_sample(fix) {
            return self.reject_gnss(problem);
        }
        if let Err(problem) = self.inputs.push_gnss(fix) {
            return self.reject_gnss(problem);
        }
        self.last_gnss = Some((fix.sequence, fix.timestamp_us));
        true
    }

    /// Returns false only when a receiver error retired the numerical history.
    fn release_gnss(&mut self, fix: ReceiverFix) -> bool {
        let sample = receiver_sample(fix).expect("queued receiver fix was validated");
        let update = self.fusion.process_gnss(sample);
        if let Some(error) = update.error {
            let problem = EstimatorIssue::Filter(error);
            // A numerical receiver-input error alone does not mean the prior
            // failed. Only a stopped core or a lost initialization contract
            // requires replacing history and invalidating retained outputs.
            let retired = update.state == FusionState::AwaitingGnssReseed
                || error == RuntimeError::RequiresInitialization;
            if retired {
                self.interrupt(problem);
            }
            self.reject_gnss(problem);
            return !retired;
        }
        true
    }

    /// Intended processing lag at this IMU's configured sample period.
    pub(crate) fn holdback_us(&self) -> u64 {
        self.last_imu.map_or(0, |last| {
            u64::from(last.interval_us) * IMU_FIFO_SAMPLES as u64
        })
    }

    #[cfg(feature = "probe")]
    pub(crate) fn released_imu_us(&self) -> Option<u64> {
        self.inputs.released_imu_us
    }

    /// Computes nominal presentation only at the caller's publication cadence.
    /// No full covariance snapshot is constructed.
    pub fn snapshot(&self) -> NavState {
        let health = self.fusion.health();
        let alignment = self.fusion.alignment_readiness();
        let solution = self.nominal_solution();
        NavState {
            solution,
            state: health.state,
            navigation_usable: health.navigation_usable
                && solution.is_some()
                && !self.interrupted
                && !self.failed,
            tilt_ready: alignment.tilt_ready,
            yaw_ready: alignment.yaw_ready,
            imu_sequence: self.last_imu.map_or(0, |last| last.sequence),
            gnss_sequence: self.last_gnss.map_or(0, |last| last.0),
            imu_discontinuities: self.imu_discontinuities,
            rejected_imu: self.rejected_imu,
            rejected_gnss: self.rejected_gnss,
            issue: self.issue,
        }
    }

    /// Processed epoch without constructing a nominal or covariance snapshot.
    pub(crate) fn timestamp_us(&self) -> Option<u64> {
        epoch_us(self.fusion.navigation()?.epoch_s())
    }

    fn nominal_solution(&self) -> Option<Solution> {
        let filter = self.fusion.navigation()?;
        let state = filter.state();
        let [latitude, longitude, altitude] = geodetic::ecef_to_geodetic(state.x_e)?;
        let q_ne = geodetic::ned_to_ecef(latitude, longitude)?.inverse();
        Some(Solution {
            timestamp_us: epoch_us(filter.epoch_s())?,
            latitude_deg: latitude.to_degrees(),
            longitude_deg: longitude.to_degrees(),
            altitude_m: altitude,
            velocity_ned_mps: (q_ne * state.v_e).into_array(),
            car_to_ned_wxyz: (q_ne * state.car_attitude()).quaternion().into_array(),
        })
    }

    // Keep the replacement filter temporary out of the steady-state worker frame.
    #[inline(never)]
    fn clear_filter(&mut self) {
        self.fusion = SensorFusion::with_config(*self.fusion.config())
            .expect("an estimator retains its validated immutable configuration");
        self.inputs = TimestampFifo::default();
        self.revision = self.revision.wrapping_add(1);
    }

    fn interrupt(&mut self, problem: EstimatorIssue) {
        if !self.interrupted || self.fusion.navigation().is_some() {
            if self.last_imu.is_some() {
                self.imu_discontinuities = self.imu_discontinuities.saturating_add(1);
            }
            self.clear_filter();
            self.interrupted = true;
        }
        self.issue = Some(problem);
    }

    fn reject_imu(&mut self, problem: EstimatorIssue) -> bool {
        self.rejected_imu = self.rejected_imu.saturating_add(1);
        self.issue = Some(problem);
        false
    }

    fn reject_gnss(&mut self, problem: EstimatorIssue) -> bool {
        self.rejected_gnss = self.rejected_gnss.saturating_add(1);
        self.issue = Some(problem);
        false
    }
}

fn epoch_us(seconds: f64) -> Option<u64> {
    let micros = (seconds * 1e6).round();
    // u64::MAX rounds up to 2^64 as f64; exclude that unrepresentable endpoint.
    (micros.is_finite() && micros >= 0.0 && micros < u64::MAX as f64).then_some(micros as u64)
}

fn receiver_sample(fix: ReceiverFix) -> Result<sensor_fusion::GnssSample, EstimatorIssue> {
    if !fix.is_capture_time {
        return Err(EstimatorIssue::GnssCaptureTimeUnavailable);
    }
    let altitude = fix
        .altitude_m
        .ok_or(EstimatorIssue::GnssAltitudeUnavailable)?;
    let velocity = fix
        .velocity_ned_mps
        .ok_or(EstimatorIssue::GnssVelocityUnavailable)?;
    let Accuracy {
        horizontal,
        vertical,
        speed,
    } = fix
        .accuracy
        .ok_or(EstimatorIssue::GnssAccuracyUnavailable)?;
    if ![horizontal, vertical, speed]
        .iter()
        .all(|value| value.is_finite() && *value > 0.0)
    {
        return Err(EstimatorIssue::GnssAccuracyUnavailable);
    }
    if !fix.latitude_deg.is_finite()
        || !(-90.0..=90.0).contains(&fix.latitude_deg)
        || !fix.longitude_deg.is_finite()
        || !(-180.0..=180.0).contains(&fix.longitude_deg)
        || !altitude.is_finite()
        || !velocity.iter().all(|value| value.is_finite())
    {
        return Err(EstimatorIssue::InvalidGnss);
    }
    Ok(sensor_fusion::GnssSample {
        t_s: fix.timestamp_us as f64 * 1e-6,
        lat_deg: fix.latitude_deg,
        lon_deg: fix.longitude_deg,
        height_m: altitude,
        vel_ned_mps: Vector3::<Ned>::from_array(velocity),
        velocity_mode: VelocityMode::ThreeDimensional,
        // The HAL supplies scalar receiver estimates, not a full covariance.
        // Use an explicit diagonal approximation without inferring precision
        // improvements or unavailable position/velocity cross-correlation.
        pos_std_m: Vector::from_array([horizontal, horizontal, vertical]),
        vel_std_mps: Vector::from_array([speed; 3]),
        velocity_covariance_ned: None,
        // Movement course from this same receiver is not independent heading.
        heading_rad: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sensor_fusion::navigation::covariance::Udu;
    use sensor_fusion::navigation::geodetic::{Car, Ecef, EARTH_RATE};
    use sensor_fusion::navigation::{prediction, NominalState};
    use sensor_fusion::MountMode;
    use stack_algebra::robotics::Rotation;

    fn config() -> Config {
        let mut config = Config::default();
        config.constraints.rear_axle = false;
        config.constraints.gyro_turn = false;
        config.timing.buffer_latency_s = 0.0;
        config
    }

    fn initialized(config: Config) -> Estimator {
        let position = geodetic::geodetic_to_ecef(0.0, 0.0, 123.0).unwrap();
        let q_en = geodetic::ned_to_ecef(0.0, 0.0).unwrap();
        let state = NominalState {
            x_e: position,
            v_e: Vector3::<Ecef>::from_array([0.0; 3]),
            q_es: q_en * Rotation::<Ned, Sensor>::identity(),
            b_f: Vector3::<Sensor>::from_array([0.0; 3]),
            b_omega: Vector3::<Sensor>::from_array([0.0; 3]),
            q_cs: Rotation::<Car, Sensor>::identity(),
            delay_s: 0.0,
            height_m: 0.0,
            rear_distance_m: 0.0,
        };
        let prior = Udu::from_diagonal(Vector::from_array([1e-4; 21])).unwrap();
        let mut estimator = Estimator::new(config).unwrap();
        estimator.fusion =
            SensorFusion::from_prior(*estimator.fusion.config(), state, prior, 1.0).unwrap();
        estimator
    }

    fn sample(sequence: u64, timestamp_us: u64) -> ImuSample {
        let position = geodetic::geodetic_to_ecef(0.0, 0.0, 123.0).unwrap();
        let q_se = (geodetic::ned_to_ecef(0.0, 0.0).unwrap() * Rotation::<Ned, Sensor>::identity())
            .inverse();
        ImuSample {
            sequence,
            timestamp_us,
            is_capture_time: true,
            sample_interval_us: 10_000,
            accel_mps2: (q_se * -prediction::gravity(position).0).into_array(),
            gyro_rps: (q_se * EARTH_RATE).into_array(),
        }
    }

    fn fix(sequence: u64, timestamp_us: u64) -> GnssFix {
        GnssFix {
            sequence,
            timestamp_us,
            is_capture_time: true,
            receiver_utc_ms: Some(1_799_999_999_999),
            latitude_deg: 0.0,
            longitude_deg: 0.0,
            altitude_m: Some(123.0),
            velocity_ned_mps: Some([0.0; 3]),
            speed_mps: 0.0,
            course_rad: Some(1.2),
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

    #[test]
    fn receiver_fields_preserve_epoch_ellipsoid_height_and_ned_units() {
        let mut input = fix(7, 1_234_567);
        input.latitude_deg = 43.0;
        input.longitude_deg = -79.0;
        input.altitude_m = Some(-23.5);
        input.velocity_ned_mps = Some([3.0, -4.0, 1.5]);
        let actual = receiver_sample(input.into()).unwrap();
        assert_eq!(actual.t_s, 1_234_567.0 * 1e-6);
        assert_eq!((actual.lat_deg, actual.lon_deg), (43.0, -79.0));
        assert_eq!(actual.height_m, -23.5);
        assert_eq!(actual.vel_ned_mps.into_array(), [3.0, -4.0, 1.5]);
        assert_eq!(actual.velocity_mode, VelocityMode::ThreeDimensional);
        assert_eq!(actual.pos_std_m.into_array(), [2.0, 2.0, 3.0]);
        assert_eq!(actual.vel_std_mps.into_array(), [0.2; 3]);
        assert_eq!(actual.heading_rad, None);
        assert_eq!(actual.velocity_covariance_ned, None);
    }

    #[test]
    fn unavailable_or_invalid_receiver_data_does_not_invent_observations() {
        let mut estimator = initialized(config());
        let before = estimator.snapshot().solution;
        let valid = fix(1, 1_010_000);
        let cases = [
            (
                GnssFix {
                    is_capture_time: false,
                    ..valid
                },
                EstimatorIssue::GnssCaptureTimeUnavailable,
            ),
            (
                GnssFix {
                    altitude_m: None,
                    ..valid
                },
                EstimatorIssue::GnssAltitudeUnavailable,
            ),
            (
                GnssFix {
                    velocity_ned_mps: None,
                    ..valid
                },
                EstimatorIssue::GnssVelocityUnavailable,
            ),
            (
                GnssFix {
                    quality: None,
                    ..valid
                },
                EstimatorIssue::GnssAccuracyUnavailable,
            ),
            (
                GnssFix {
                    altitude_m: Some(f64::NAN),
                    ..valid
                },
                EstimatorIssue::InvalidGnss,
            ),
            (
                GnssFix {
                    velocity_ned_mps: Some([0.0, 0.0, f32::NAN]),
                    ..valid
                },
                EstimatorIssue::InvalidGnss,
            ),
            (
                GnssFix {
                    latitude_deg: 91.0,
                    ..valid
                },
                EstimatorIssue::InvalidGnss,
            ),
        ];
        for (input, issue) in cases {
            assert!(!estimator.on_gnss(input));
            assert_eq!(estimator.snapshot().issue, Some(issue));
            assert_eq!(estimator.snapshot().solution, before);
        }
        let mut invalid_accuracy = valid;
        invalid_accuracy
            .quality
            .as_mut()
            .unwrap()
            .speed_accuracy_mps = 0.0;
        assert!(!estimator.on_gnss(invalid_accuracy));
        assert_eq!(estimator.snapshot().rejected_gnss, 8);
        assert_eq!(estimator.snapshot().imu_discontinuities, 0);
        assert!(estimator.on_gnss(valid));
        assert_eq!(estimator.snapshot().gnss_sequence, 1);
    }

    #[test]
    fn physical_acceleration_and_gyro_rates_retain_si_scale_and_direction() {
        let mut accelerating = initialized(config());
        let mut turning = initialized(config());
        for i in 0..=50 + IMU_FIFO_SAMPLES as u64 {
            let mut forward = sample(i, 1_000_000 + i * 10_000);
            forward.accel_mps2[0] += 2.0;
            assert!(accelerating.on_imu(forward));
            let mut turn = sample(i, forward.timestamp_us);
            turn.gyro_rps[2] += 0.2;
            assert!(turning.on_imu(turn));
        }
        let forward = accelerating.snapshot().solution.unwrap();
        assert_eq!(forward.timestamp_us, 1_500_000);
        assert!((forward.velocity_ned_mps[0] - 1.0).abs() < 0.002);
        assert!(forward.velocity_ned_mps[1].abs() < 0.002);
        assert!(forward.velocity_ned_mps[2].abs() < 0.002);
        let attitude = turning.snapshot().solution.unwrap().car_to_ned_wxyz;
        let yaw = 2.0 * attitude[3].atan2(attitude[0]);
        assert!((yaw - 0.1).abs() < 0.0002);
    }

    #[test]
    fn one_missing_sample_reinitializes_only_the_affected_source() {
        let mut primary = initialized(config());
        let mut secondary = initialized(config());
        assert_eq!(primary.revision(), 0);
        assert!(primary.on_imu(sample(10, 1_000_000)));
        assert!(secondary.on_imu(sample(20, 1_000_000)));
        assert!(primary.on_imu(sample(12, 1_020_000)));
        assert!(secondary.on_imu(sample(21, 1_010_000)));
        assert_eq!(primary.snapshot().solution, None);
        assert_eq!(primary.snapshot().imu_discontinuities, 1);
        assert_eq!(
            primary.snapshot().issue,
            Some(EstimatorIssue::ImuDiscontinuity)
        );
        assert_eq!(primary.snapshot().imu_sequence, 12);
        assert_eq!(primary.revision(), 1);
        assert!(secondary.snapshot().solution.is_some());
        assert_eq!(secondary.snapshot().imu_discontinuities, 0);
        assert_eq!(secondary.revision(), 0);
        assert!(primary.on_imu(sample(13, 1_030_000)));
        assert_eq!(primary.snapshot().imu_discontinuities, 1);
        assert_eq!(primary.revision(), 1);
    }

    #[test]
    fn duplicate_or_reordered_inputs_do_not_erase_a_newer_trajectory() {
        let mut estimator = initialized(config());
        assert!(estimator.on_imu(sample(10, 1_000_000)));
        assert!(estimator.on_imu(sample(11, 1_010_000)));
        let before = estimator.snapshot().solution;
        for stale in [
            sample(10, 1_000_000),
            sample(11, 1_010_000),
            sample(9, 1_020_000),
        ] {
            assert!(!estimator.on_imu(stale));
            assert_eq!(estimator.snapshot().solution, before);
            assert_eq!(estimator.snapshot().imu_sequence, 11);
        }
        assert_eq!(estimator.snapshot().imu_discontinuities, 0);
        assert_eq!(estimator.snapshot().rejected_imu, 3);
        assert_eq!(estimator.revision(), 0);
        let receiver = fix(3, 1_020_000);
        assert!(estimator.on_gnss(receiver));
        assert!(!estimator.on_gnss(receiver));
        assert_eq!(estimator.snapshot().solution, before);
        assert_eq!(
            estimator.snapshot().issue,
            Some(EstimatorIssue::GnssOutOfOrder)
        );
        assert_eq!(estimator.revision(), 0);
    }

    #[test]
    fn reception_time_samples_suspend_once_and_preserve_new_startup_fixes() {
        let mut profile = config();
        profile.initialization.mount_mode = MountMode::Manual(Rotation::identity());
        let mut estimator = Estimator::new(profile).unwrap();
        let mut uncaptured = sample(0, 0);
        uncaptured.is_capture_time = false;
        assert!(!estimator.on_imu(uncaptured));
        assert_eq!(estimator.revision(), 1);
        assert!(estimator.on_gnss(GnssFix {
            velocity_ned_mps: Some([6.0, 0.0, 0.0]),
            speed_mps: 6.0,
            ..fix(1, 50_000)
        }));
        uncaptured.sequence = 1;
        uncaptured.timestamp_us = 10_000;
        assert!(!estimator.on_imu(uncaptured));
        assert_eq!(estimator.revision(), 1);
        // A repeated unsupported sample must not reconstruct the filter and
        // discard the valid receiver fix already retained for fresh startup.
        for sequence in 2..=10 + IMU_FIFO_SAMPLES as u64 {
            assert!(estimator.on_imu(sample(sequence, sequence * 10_000)));
        }
        assert!(estimator.snapshot().solution.is_some());
        assert_eq!(estimator.snapshot().rejected_imu, 2);
        assert_eq!(estimator.snapshot().gnss_sequence, 1);
    }

    #[test]
    fn receiver_lateness_uses_acquisition_epoch_without_rewriting_it() {
        let mut profile = config();
        profile.timing.buffer_latency_s = 0.1;
        let mut estimator = initialized(profile);
        assert_eq!(estimator.fusion.config().timing.buffer_latency_s, 0.0);
        assert_eq!(
            estimator.fusion.config().initialization.prior_std
                [sensor_fusion::navigation::state::ErrorIndex::DELAY],
            0.1
        );
        let last_arrival = IMU_FIFO_SAMPLES as u64 + 7;
        for sequence in 0..=last_arrival {
            assert!(estimator.on_imu(sample(sequence, 1_000_000 + sequence * 10_000)));
        }
        assert_eq!(estimator.timestamp_us(), Some(1_070_000));
        assert!(!estimator.on_gnss(fix(1, 1_070_000)));
        assert_eq!(
            estimator.snapshot().issue,
            Some(EstimatorIssue::GnssTooLate)
        );
        assert!(estimator.on_gnss(fix(1, 1_080_000)));
        for sequence in last_arrival + 1..=last_arrival + 5 {
            assert!(estimator.on_imu(sample(sequence, 1_000_000 + sequence * 10_000)));
        }
        let before = estimator.snapshot().solution;
        assert!(!estimator.on_gnss(fix(2, 1_090_000)));
        assert_eq!(estimator.snapshot().solution, before);
        assert_eq!(
            estimator.snapshot().issue,
            Some(EstimatorIssue::GnssTooLate)
        );
        assert_eq!(estimator.revision(), 0);
        assert!(estimator.on_gnss(fix(3, 1_140_000)));
    }

    #[test]
    fn numerical_receiver_input_errors_preserve_history_but_sticky_failures_retire_it() {
        let mut estimator = initialized(config());
        let mut reference = initialized(config());
        let mut oversized = fix(1, 1_010_000);
        oversized.quality.as_mut().unwrap().horizontal_accuracy_m = f32::MAX;
        assert!(estimator.on_gnss(oversized));
        for i in 0..=IMU_FIFO_SAMPLES as u64 + 1 {
            let input = sample(i, 1_000_000 + i * 10_000);
            assert!(reference.on_imu(input));
            assert!(estimator.on_imu(input));
        }
        assert!(matches!(
            estimator.snapshot().issue,
            Some(EstimatorIssue::Filter(RuntimeError::Filter(_)))
        ));
        assert_eq!(estimator.snapshot().solution, reference.snapshot().solution);
        assert_eq!(estimator.revision(), 0);

        // Exercise an actual stopped upstream core, rather than synthesizing
        // an error enum. Its prior remains present but can no longer propagate.
        let failed = estimator.fusion.process_imu(sensor_fusion::ImuSample {
            t_s: 1.02,
            gyro_radps: Vector3::from_array(sample(0, 0).gyro_rps),
            accel_mps2: Vector3::from_array([f32::MAX; 3]),
        });
        assert!(matches!(failed.error, Some(RuntimeError::Filter(_))));
        assert_eq!(failed.state, FusionState::AwaitingGnssReseed);
        assert!(estimator.on_gnss(fix(2, 1_020_000)));
        let next = IMU_FIFO_SAMPLES as u64 + 2;
        assert!(!estimator.on_imu(sample(next, 1_000_000 + next * 10_000)));
        assert_eq!(estimator.snapshot().solution, None);
        assert_eq!(estimator.revision(), 1);
    }

    #[test]
    fn asynchronous_instances_match_their_individual_filter_runs() {
        let profile = config();
        let mut primary = initialized(profile);
        let mut secondary = initialized(profile);
        let mut reference_primary = initialized(profile).fusion;
        let mut reference_secondary = initialized(profile).fusion;
        // The receiver arrives after the matching primary IMU endpoint, and
        // lies between two secondary endpoints. Both remain in the FIFO.
        let receiver = fix(1, 1_020_000);
        let mut primary_inputs = Vec::new();
        let mut secondary_inputs = Vec::new();
        for i in 0..20 {
            if i == 2 + IMU_FIFO_SAMPLES as u64 {
                assert!(primary.on_gnss(receiver));
                assert!(secondary.on_gnss(receiver));
            }
            let mut a = sample(10 + i, 1_000_000 + i * 10_000);
            let mut b = sample(100 + i, 1_000_000 + i * 9_616);
            b.sample_interval_us = 9_616;
            a.gyro_rps[2] += 0.1;
            b.gyro_rps[2] -= 0.2;
            if i % 2 == 0 {
                assert!(primary.on_imu(a));
                assert!(secondary.on_imu(b));
            } else {
                assert!(secondary.on_imu(b));
                assert!(primary.on_imu(a));
            }
            primary_inputs.push(a);
            secondary_inputs.push(b);
        }
        for (reference, inputs) in [
            (&mut reference_primary, &primary_inputs),
            (&mut reference_secondary, &secondary_inputs),
        ] {
            let mut pending = Some(receiver_sample(receiver.into()).unwrap());
            for input in &inputs[..inputs.len() - IMU_FIFO_SAMPLES] {
                if input.timestamp_us >= receiver.timestamp_us {
                    if let Some(fix) = pending.take() {
                        assert_eq!(reference.process_gnss(fix).error, None);
                    }
                }
                assert_eq!(
                    reference
                        .process_imu(sensor_fusion::ImuSample {
                            t_s: input.timestamp_us as f64 * 1e-6,
                            gyro_radps: Vector3::from_array(input.gyro_rps),
                            accel_mps2: Vector3::from_array(input.accel_mps2),
                        })
                        .error,
                    None
                );
            }
        }
        for (actual, expected) in [
            (&primary, &reference_primary),
            (&secondary, &reference_secondary),
        ] {
            let actual = actual.fusion.navigation().unwrap();
            let expected = expected.navigation().unwrap();
            assert_eq!(actual.epoch_s(), expected.epoch_s());
            assert_eq!(actual.state().to_array(), expected.state().to_array());
            assert_eq!(
                actual.covariance().to_covariance(),
                expected.covariance().to_covariance()
            );
        }
        assert_ne!(primary.snapshot().solution, secondary.snapshot().solution);
        assert_eq!(primary.snapshot().imu_sequence, 29);
        assert_eq!(secondary.snapshot().imu_sequence, 119);
    }

    #[test]
    fn future_receiver_queue_is_bounded_and_released_before_imu_endpoints() {
        let mut estimator = initialized(config());
        for i in 1..=3 {
            assert!(estimator.on_gnss(fix(i, 1_000_000 + i * 10_000)));
        }
        assert!(!estimator.on_gnss(fix(4, 1_040_000)));
        assert_eq!(
            estimator.snapshot().issue,
            Some(EstimatorIssue::GnssBufferFull)
        );
        assert_eq!(estimator.timestamp_us(), Some(1_000_000));
        for i in 0..=IMU_FIFO_SAMPLES as u64 + 3 {
            assert!(estimator.on_imu(sample(i, 1_000_000 + i * 10_000)));
        }
        assert_eq!(estimator.timestamp_us(), Some(1_030_000));
        assert_eq!(estimator.snapshot().rejected_gnss, 1);
        assert!(estimator.on_gnss(fix(4, 1_040_000)));
        // The next lifetime may restart sequence numbers and timestamps.
        estimator.reset();
        assert!(estimator.on_gnss(fix(1, 100_000)));
        assert!(estimator.on_imu(sample(1, 100_000)));
    }

    #[test]
    fn terminal_failure_requires_explicit_reset_and_keeps_counters() {
        let mut estimator = initialized(config());
        assert!(estimator.on_imu(sample(10, 1_000_000)));
        estimator.fail();
        assert_eq!(estimator.revision(), 1);
        assert!(!estimator.on_imu(sample(11, 1_010_000)));
        assert!(!estimator.on_gnss(fix(1, 1_010_000)));
        assert_eq!(estimator.snapshot().solution, None);
        assert_eq!(
            estimator.snapshot().issue,
            Some(EstimatorIssue::SourceFailed)
        );
        estimator.reset();
        assert_eq!(estimator.revision(), 2);
        assert!(estimator.on_imu(sample(0, 2_000_000)));
        assert_eq!(estimator.snapshot().rejected_imu, 1);
        assert_eq!(estimator.snapshot().rejected_gnss, 1);
        assert_eq!(estimator.snapshot().imu_discontinuities, 1);
        assert_eq!(estimator.snapshot().solution, None);
    }

    #[test]
    fn solution_epoch_conversion_rejects_invalid_or_out_of_range_values() {
        assert_eq!(epoch_us(1.234_567), Some(1_234_567));
        assert_eq!(epoch_us(0.0), Some(0));
        assert_eq!(epoch_us(-1.0), None);
        assert_eq!(epoch_us(f64::NAN), None);
        assert_eq!(epoch_us(f64::INFINITY), None);
        assert_eq!(epoch_us(u64::MAX as f64 / 1e6), None);
    }
}
