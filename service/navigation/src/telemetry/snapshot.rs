//! The sensor layout of the versioned navigation telemetry protocol.

pub use crate::observations::Reading;
use crate::telemetry::ClockAnchor;

/// Optional qualified navigation estimate in BLE telemetry. Coordinates are
/// distinct from the receiver's raw GNSS fix, and the IMU number is one-based.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    /// Estimated solution epoch on the shared monotonic clock, in microseconds.
    pub timestamp_us: u64,
    /// WGS84 latitude in decimal degrees.
    pub latitude_deg: f64,
    /// WGS84 longitude in decimal degrees.
    pub longitude_deg: f64,
    /// IMU lane index of the selected estimate.
    pub imu: u8,
    /// Qualified vehicle heading clockwise from north, in degrees (0–359).
    pub heading_deg: Option<u16>,
}

/// Two IMU channels and one GNSS receiver, as defined by the telemetry wire
/// contract. Applications choose the actual devices and freshness deadlines.
/// Unconfigured sources have no live data and are represented as waiting.
#[derive(Clone, Copy)]
pub struct Snapshot {
    /// Latest readings from the two possible motion sources.
    pub imu: [Reading<imu::ImuSample>; 2],
    /// Latest GNSS position reading with current availability.
    pub gnss: Reading<gnss::GnssFix>,
    /// Optional estimated UTC mapping for sensor telemetry.
    pub clock: Option<ClockAnchor>,
}

impl From<crate::observations::Snapshot<2>> for Snapshot {
    fn from(snapshot: crate::observations::Snapshot<2>) -> Self {
        Self {
            imu: snapshot.imu,
            gnss: snapshot.gnss.unwrap_or(Reading::Waiting),
            clock: None,
        }
    }
}

/// Adapt a natural one-IMU observation source without adding a subscription.
/// The second protocol slot remains waiting; no source is discarded.
impl From<crate::observations::Snapshot<1>> for Snapshot {
    fn from(snapshot: crate::observations::Snapshot<1>) -> Self {
        Self {
            imu: [snapshot.imu[0], Reading::Waiting],
            gnss: snapshot.gnss.unwrap_or(Reading::Waiting),
            clock: None,
        }
    }
}

/// Stable textual state names used by telemetry peers and human-readable output.
pub fn reading_status<T>(reading: &Reading<T>) -> &'static str {
    match reading {
        Reading::Waiting => "waiting",
        Reading::Live(_) => "live",
        Reading::Stale => "stale",
        Reading::Fault => "fault",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_gnss_has_no_live_data_and_does_not_panic() {
        let snapshot = Snapshot::from(crate::observations::Snapshot {
            imu: [Reading::Waiting; 2],
            gnss: None,
        });
        assert_eq!(snapshot.gnss, Reading::Waiting);
        assert!(snapshot.clock.is_none());
    }
}
