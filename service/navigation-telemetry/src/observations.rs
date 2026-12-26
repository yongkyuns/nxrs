//! Compose independent sensor publications into the telemetry observation layout.
//! This module owns values and adapters, with no acquisition sessions or estimator.
pub use messaging::reading::Reading;
use std::time::{Duration, Instant};

/// Complete latest values for the configured sensors; no cross-source transaction.
#[derive(Clone, Copy)]
pub struct Snapshot<const IMUS: usize> {
    pub imu: [Reading<imu::ImuSample>; IMUS],
    pub gnss: Option<Reading<gnss::GnssFix>>,
}

enum Input {
    Imu(usize, imu::Event),
    Gnss(gnss::Event),
}

pub struct Observation {
    input: Input,
    received: Instant,
}

/// A sample carried by an observation, with its original acquisition metadata.
#[derive(Clone, Copy)]
pub enum Measurement {
    Imu(usize, imu::ImuSample),
    Temperature(usize, imu::TemperatureReading),
    Gnss(gnss::GnssFix),
}

impl Observation {
    /// An IMU event with its original reception time and configured ordinal.
    pub fn imu(index: usize, event: imu::Event, received: Instant) -> Self {
        Self {
            input: Input::Imu(index, event),
            received,
        }
    }

    /// A receiver event with its original reception time.
    pub fn gnss(event: gnss::Event, received: Instant) -> Self {
        Self {
            input: Input::Gnss(event),
            received,
        }
    }

    /// Receiver UTC and its callback receipt time. UTC refers to the solution
    /// epoch. The receipt time alone cannot establish clock synchronization.
    pub fn gnss_time(&self) -> Option<(gnss::TimeReport, Instant)> {
        match self.input {
            Input::Gnss(gnss::Event::Time(report)) => Some((report, self.received)),
            _ => None,
        }
    }

    pub fn fault(&self) -> Option<SensorFault> {
        match self.input {
            Input::Imu(index, imu::Event::Failed(error)) => Some(SensorFault::Imu(index, error)),
            Input::Gnss(gnss::Event::Failed(error)) => Some(SensorFault::Gnss(error)),
            _ => None,
        }
    }

    pub fn measurement(&self) -> Option<Measurement> {
        match self.input {
            Input::Imu(index, imu::Event::Sample(sample)) => Some(Measurement::Imu(index, sample)),
            Input::Imu(index, imu::Event::Temperature(reading)) => {
                Some(Measurement::Temperature(index, reading))
            }
            Input::Gnss(gnss::Event::Fix(fix)) => Some(Measurement::Gnss(fix)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SensorFault {
    Imu(usize, imu::DeviceError),
    Gnss(gnss::DeviceError),
}

/// Product-selected source writers. Each writer belongs to its independent service.
pub struct ObservationPublishers<const IMUS: usize, const READERS: usize> {
    pub imu: [imu_service::Publisher<READERS>; IMUS],
    pub gnss: Option<gnss_service::Publisher<READERS>>,
}

/// One consumer owns a fixed set of independent latest-value readers.
pub struct ObservationReader<const IMUS: usize> {
    imu: [imu_service::Reader; IMUS],
    gnss: Option<gnss_service::Reader>,
}
impl<const IMUS: usize> ObservationReader<IMUS> {
    pub fn snapshot(&mut self, now: Instant) -> Snapshot<IMUS> {
        Snapshot {
            imu: self.imu.each_mut().map(|reader| reader.reading(now)),
            gnss: self.gnss.as_mut().map(|reader| reader.reading(now)),
        }
    }
    pub fn satellites(&mut self, now: Instant) -> Reading<gnss::SatelliteReport> {
        self.gnss
            .as_mut()
            .map_or(Reading::Waiting, |reader| reader.satellites(now))
    }
}

/// Allocate a set of independent writers and readers before opening devices.
/// Each source owns its retained fault and fixed fanout storage.
pub fn publication<const IMUS: usize, const READERS: usize>(
    imu_fresh_for: Duration,
    gnss_fresh_for: Option<Duration>,
) -> (
    ObservationPublishers<IMUS, READERS>,
    [ObservationReader<IMUS>; READERS],
) {
    assert!(READERS > 0, "observation publication requires a reader");
    let mut imu_readers: [[Option<_>; READERS]; IMUS] =
        std::array::from_fn(|_| std::array::from_fn(|_| None));
    let imu = std::array::from_fn(|index| {
        let (source, readers) = imu_service::publication(imu_fresh_for);
        imu_readers[index] = readers.map(Some);
        source
    });
    let mut gnss_readers: [Option<gnss_service::Reader>; READERS] = std::array::from_fn(|_| None);
    let gnss = gnss_fresh_for.map(|fresh_for| {
        let (source, readers) = gnss_service::publication(fresh_for);
        gnss_readers = readers.map(Some);
        source
    });
    let readers = std::array::from_fn(|reader| ObservationReader {
        imu: std::array::from_fn(|source| imu_readers[source][reader].take().unwrap()),
        gnss: gnss_readers[reader].take(),
    });
    (ObservationPublishers { imu, gnss }, readers)
}
#[cfg(test)]
mod tests {
    use super::*;
    use messaging::reading::Received;

    #[test]
    fn independent_readers_coalesce_and_preserve_receipt_and_fault() {
        let freshness = Duration::from_millis(500);
        let (publishers, [mut active, mut delayed]) = publication::<1, 2>(freshness, None);
        let [mut writer] = publishers.imu;
        let received = Instant::now();
        let mut sample = imu::ImuSample {
            sequence: 0,
            timestamp_us: 0,
            is_capture_time: false,
            sample_interval_us: 10_000,
            accel_mps2: [0.0; 3],
            gyro_rps: [0.0; 3],
        };
        for sequence in 1..=100 {
            sample.sequence = sequence;
            assert!(!writer.record(Received {
                value: imu::Event::Sample(sample),
                at: received
            }));
            assert_eq!(active.snapshot(received).imu, [Reading::Live(sample)]);
        }
        assert_eq!(delayed.snapshot(received).imu, [Reading::Live(sample)]);
        assert_eq!(delayed.snapshot(received + freshness).imu, [Reading::Stale]);
        assert_eq!(delayed.snapshot(received).gnss, None);
        assert!(writer.record(Received {
            value: imu::Event::Failed(imu::DeviceError::Io),
            at: received
        }));
        assert!(!writer.record(Received {
            value: imu::Event::Sample(sample),
            at: received
        }));
        assert_eq!(active.snapshot(received).imu, [Reading::Fault]);
        assert_eq!(delayed.snapshot(received).imu, [Reading::Fault]);
    }
}
