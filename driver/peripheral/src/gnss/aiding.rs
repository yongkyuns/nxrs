//! Receiver initialization inputs and opaque assistance artifacts. The caller
//! supplies one monotonic microsecond timebase for observations and progress;
//! values cannot cross a reboot or an unaccounted suspend. Source selection and
//! provenance stay with the caller. A submitted estimate is not an independent
//! receiver observation.
use core::time::Duration;
use std::time::Instant;

/// Opaque receiver-compatible artifact format. Consumers forward it unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatId(pub [u8; 4]);

/// Assistance content, independent of whether it came from a network or storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Product {
    /// Live assistance content for the receiver.
    Live,
    /// Predicted assistance content for a future validity interval.
    Predicted,
}

/// One complete payload. Submission transfers its allocation without copying.
/// The receiver validates its format and contents before writing any bytes.
#[derive(Debug)]
pub struct Artifact {
    /// Receiver-specific assistance format identifier.
    pub format: FormatId,
    /// Whether the payload contains live or predicted assistance.
    pub product: Product,
    /// Complete owned receiver-compatible payload.
    pub data: Box<[u8]>,
}

/// The assistance inputs and size limit supported by this receiver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArtifactCapabilities {
    /// Receiver-specific assistance format identifier.
    pub format: FormatId,
    /// Live assistance is supported.
    pub live: bool,
    /// Predicted assistance is supported.
    pub predicted: bool,
    /// Receiver admission/validation bound, not a service response-size promise.
    pub max_bytes: usize,
}

/// Aiding operations admitted by the selected receiver.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// Time initialization is supported.
    pub time: bool,
    /// Three-dimensional WGS84 position, including ellipsoid altitude.
    pub position: bool,
    /// Artifact configuration when assistance payloads are supported.
    pub artifact: Option<ArtifactCapabilities>,
}

/// Errors before an aiding operation completes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitError {
    /// The requested aiding input or format is unsupported.
    Unsupported,
    /// Another aiding operation is still active or retaining a result.
    Busy,
    /// The hint, clock domain, uncertainty or artifact is invalid.
    InvalidInput,
    /// The observation or payload is no longer within its permitted age.
    Expired,
    /// The receiver session has stopped.
    Stopped,
    /// Transport or receiver operation failed.
    Io,
}

/// Reason an admitted aiding input could not be accepted by the receiver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    /// A sufficiently valid time estimate is unavailable.
    NoTime,
    /// The receiver cannot use the requested input.
    Unsupported,
    /// The receiver rejected the data.
    InvalidData,
    /// The receiver could not store the assistance.
    Storage,
    /// The receiver is temporarily unable to accept assistance.
    NotReady,
}

/// Delivery evidence, never proof of improved navigation or independent time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The receiver acknowledged the assistance.
    Accepted,
    /// Complete transport write without an unambiguous receiver acknowledgement.
    Unconfirmed,
    /// Receiver or local validation rejected the assistance with the given reason.
    Rejected(Rejection),
    /// The assistance operation reached its deadline.
    TimedOut,
    /// The owner cancelled the assistance operation.
    Cancelled,
}

/// Progress of one admitted aiding operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// No aiding operation is active.
    Idle,
    /// Transport write readiness is needed to continue.
    Writing,
    /// Keep write readiness enabled, and advance no later than this protocol
    /// deadline even if the transport remains unwritable and input is quiet.
    WritingUntil(Instant),
    /// The operation is waiting for a receiver acknowledgement.
    AwaitingAck,
    /// No write readiness is needed before this wake. The owner still observes
    /// the transaction deadline and continues ordinary acquisition meanwhile.
    WaitingUntil(Instant),
    /// Terminal result of the operation.
    Complete(Result<Outcome, SubmitError>),
}

/// UTC at `observed_at_us`, with an error bound including source/receipt error.
/// The adapter may conservatively overstate this bound as receiver accuracy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeAid {
    /// UTC time in Unix milliseconds at the observation.
    pub unix_time_ms: i64,
    /// Observation time in microseconds on the caller's monotonic clock.
    pub observed_at_us: u64,
    /// Conservative error bound of the original UTC observation.
    pub uncertainty: Duration,
    /// Maximum permitted age of the observation.
    pub max_age: Duration,
    /// Maximum additional clock error per million elapsed microseconds.
    pub drift_ppm: u32,
}

impl TimeAid {
    /// Advance UTC and widen uncertainty, rounding discarded fractions outward.
    /// The receiver adapter adds its own delivery/encoding uncertainty.
    pub fn at(self, now_us: u64) -> Result<(i64, Duration), SubmitError> {
        let elapsed = age(self.observed_at_us, self.max_age, now_us)?;
        let utc = self
            .unix_time_ms
            .checked_add(
                (elapsed / 1_000)
                    .try_into()
                    .map_err(|_| SubmitError::InvalidInput)?,
            )
            .ok_or(SubmitError::InvalidInput)?;
        let drift_ns = (u128::from(elapsed) * u128::from(self.drift_ppm)).div_ceil(1_000);
        let drift = Duration::new(
            (drift_ns / 1_000_000_000)
                .try_into()
                .map_err(|_| SubmitError::InvalidInput)?,
            (drift_ns % 1_000_000_000) as u32,
        );
        let uncertainty = self
            .uncertainty
            .checked_add(drift)
            .and_then(|value| value.checked_add(Duration::from_micros(elapsed % 1_000)))
            .ok_or(SubmitError::InvalidInput)?;
        Ok((utc, uncertainty))
    }
}

/// A coarse 3D position at `observed_at_us`. Altitude is above the WGS84
/// ellipsoid, not mean sea level. Supply a conservative 3D standard deviation;
/// source confidence radii require a documented conversion by the caller.
/// `max_speed_mps` bounds displacement, including vertical motion, after the
/// observation. Zero explicitly asserts stationary operation through max_age.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionAid {
    /// WGS84 latitude in decimal degrees.
    pub latitude_deg: f64,
    /// WGS84 longitude in decimal degrees.
    pub longitude_deg: f64,
    /// Altitude above the WGS84 ellipsoid in metres.
    pub altitude_m: f64,
    /// Conservative three-dimensional position standard deviation in metres.
    pub accuracy_m: f32,
    /// Observation time in microseconds on the caller's monotonic clock.
    pub observed_at_us: u64,
    /// Maximum permitted age of the observation.
    pub max_age: Duration,
    /// Conservative displacement-rate bound in metres per second.
    pub max_speed_mps: f32,
}

impl PositionAid {
    /// Return the uncertainty widened for elapsed motion; reject invalid or expired estimates.
    pub fn accuracy_at(self, now_us: u64) -> Result<f64, SubmitError> {
        let elapsed = age(self.observed_at_us, self.max_age, now_us)?;
        if !(-90.0..=90.0).contains(&self.latitude_deg)
            || !(-180.0..=180.0).contains(&self.longitude_deg)
            || !self.altitude_m.is_finite()
            || !self.accuracy_m.is_finite()
            || self.accuracy_m <= 0.0
            || !self.max_speed_mps.is_finite()
            || self.max_speed_mps < 0.0
        {
            return Err(SubmitError::InvalidInput);
        }
        Ok(f64::from(self.accuracy_m)
            + f64::from(self.max_speed_mps) * elapsed as f64 / 1_000_000.0)
    }
}

/// One time or position initialization hint.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Aid {
    /// UTC initialization input.
    Time(TimeAid),
    /// Coarse three-dimensional position initialization input.
    Position(PositionAid),
}

impl Aid {
    /// Validate the input and its age against the caller's current monotonic time.
    pub fn validate(self, now_us: u64) -> Result<(), SubmitError> {
        match self {
            Self::Time(value) => value.at(now_us).map(|_| ()),
            Self::Position(value) => value.accuracy_at(now_us).map(|_| ()),
        }
    }
}

fn age(observed_at_us: u64, max_age: Duration, now_us: u64) -> Result<u64, SubmitError> {
    if max_age.is_zero() {
        return Err(SubmitError::InvalidInput);
    }
    let elapsed = now_us
        .checked_sub(observed_at_us)
        .ok_or(SubmitError::InvalidInput)?;
    if Duration::from_micros(elapsed) > max_age {
        return Err(SubmitError::Expired);
    }
    Ok(elapsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_preserves_epoch_and_bounds_holdover_and_quantization() {
        let estimate = TimeAid {
            unix_time_ms: 1_800_000_000_000,
            observed_at_us: 1_000_000,
            uncertainty: Duration::from_millis(10),
            max_age: Duration::from_secs(60),
            drift_ppm: 20,
        };
        let (utc, error) = estimate.at(11_000_001).unwrap();
        assert_eq!(utc, 1_800_000_010_000);
        assert_eq!(error, Duration::from_nanos(10_201_001));
        assert_eq!(estimate.at(999_999), Err(SubmitError::InvalidInput));
        assert_eq!(estimate.at(61_000_001), Err(SubmitError::Expired));
        assert_eq!(
            TimeAid {
                unix_time_ms: i64::MAX,
                ..estimate
            }
            .at(1_001_000),
            Err(SubmitError::InvalidInput)
        );
    }

    #[test]
    fn time_rounding_carries_seconds_and_rejects_uncertainty_overflow() {
        let estimate = TimeAid {
            unix_time_ms: 1_000,
            observed_at_us: 0,
            uncertainty: Duration::new(7, 999_999_999),
            max_age: Duration::from_secs(1),
            drift_ppm: 1,
        };
        // One microsecond loses 1 us in UTC and adds 1 ns of rounded drift.
        assert_eq!(estimate.at(1), Ok((1_000, Duration::new(8, 1_000))));
        // At a whole millisecond only the 1 ns drift remains.
        assert_eq!(estimate.at(1_000), Ok((1_001, Duration::from_secs(8))));
        assert_eq!(
            TimeAid {
                uncertainty: Duration::new(u64::MAX, 999_998_998),
                ..estimate
            }
            .at(1),
            Ok((1_000, Duration::MAX))
        );
        assert_eq!(
            TimeAid {
                uncertainty: Duration::new(u64::MAX, 999_998_999),
                ..estimate
            }
            .at(1),
            Err(SubmitError::InvalidInput)
        );
    }

    #[test]
    fn old_positions_widen_and_invalid_coordinates_never_become_seeds() {
        let estimate = PositionAid {
            latitude_deg: 43.4,
            longitude_deg: -79.7,
            altitude_m: 120.0,
            accuracy_m: 10.0,
            observed_at_us: 1_000,
            max_age: Duration::from_secs(30),
            max_speed_mps: 40.0,
        };
        assert_eq!(estimate.accuracy_at(10_001_000), Ok(410.0));
        assert_eq!(estimate.accuracy_at(30_001_001), Err(SubmitError::Expired));
        for (latitude_deg, longitude_deg) in [
            (f64::NAN, 0.0),
            (0.0, f64::NAN),
            (f64::INFINITY, 0.0),
            (0.0, f64::NEG_INFINITY),
            (90.1, 0.0),
            (0.0, -180.1),
        ] {
            assert_eq!(
                PositionAid {
                    latitude_deg,
                    longitude_deg,
                    ..estimate
                }
                .accuracy_at(1_000),
                Err(SubmitError::InvalidInput)
            );
        }
        assert_eq!(
            PositionAid {
                altitude_m: f64::NAN,
                ..estimate
            }
            .accuracy_at(1_000),
            Err(SubmitError::InvalidInput)
        );
        assert_eq!(
            PositionAid {
                max_speed_mps: -1.0,
                ..estimate
            }
            .accuracy_at(1_000),
            Err(SubmitError::InvalidInput)
        );
    }
}
