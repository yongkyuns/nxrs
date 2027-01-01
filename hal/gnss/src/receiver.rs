//! Stream metadata around a normalized synchronous receiver.
use crate::{
    Constellation, DeviceError, Event, FixQuality, GnssFix, SatelliteReport, SatelliteSignal,
    SatelliteStatus, TimeReport,
};
use peripheral::gnss::{Receiver as Protocol, Report};

pub(crate) struct Receiver<R> {
    pub(crate) source: R,
    freshness: Freshness,
    sequence: u64,
    last_timestamp: Option<u64>,
    pulse: crate::pps::Sync,
}
impl<R: Protocol> Receiver<R> {
    pub(crate) fn new(source: R) -> Self {
        Self {
            source,
            freshness: Freshness::default(),
            sequence: 0,
            last_timestamp: None,
            pulse: crate::pps::Sync::default(),
        }
    }
    pub(crate) fn observe_edge(&mut self, sequence: usize, time_us: u64) {
        self.pulse.edge(sequence, time_us);
    }
    pub(crate) fn read_events(
        &mut self,
        now_us: u64,
        mut emit: impl FnMut(Result<Event, DeviceError>),
    ) -> Result<(), DeviceError> {
        self.source
            .read_available(|event| {
                let report = match event {
                    Ok(Report::Fix(report)) => report,
                    Ok(Report::NoFix { epoch_ms }) => {
                        if self.freshness.admit::<R>(epoch_ms, Kind::NoFix) {
                            emit(Ok(Event::NoFix));
                        }
                        return;
                    }
                    Ok(Report::Time(report)) => {
                        if self.freshness.admit::<R>(report.epoch_ms, Kind::Time) {
                            emit(Ok(Event::Time(TimeReport {
                                unix_seconds: report.unix_seconds,
                                nanoseconds: report.nanoseconds,
                                time_accuracy_ns: report.time_accuracy_ns,
                                pps: self
                                    .pulse
                                    .utc_second(&report, now_us)
                                    .map(|(unix_seconds, timestamp_us)| crate::PpsTime {
                                        unix_seconds,
                                        timestamp_us,
                                    }),
                            })));
                        }
                        return;
                    }
                    Ok(Report::Pulse(pulse)) => {
                        self.pulse.report(pulse, now_us);
                        return;
                    }
                    Ok(Report::Satellites(report)) => {
                        emit(Ok(Event::Satellites(SatelliteReport::new(
                            report.status.visible,
                            report.status.tracked,
                            report.status.mean_cn0_db_hz,
                            report.interval_ms,
                            report.measured,
                            report.signals.iter().map(|signal| SatelliteSignal {
                                constellation: constellation(signal.constellation),
                                id: signal.id,
                                cn0_db_hz: signal.cn0_db_hz,
                            }),
                        ))));
                        return;
                    }
                    Err(error) => return emit(Err(map_error(error))),
                };
                if !self.freshness.admit::<R>(report.epoch_ms, Kind::Fix) {
                    return;
                }
                self.sequence = self.sequence.saturating_add(1);
                let capture = self
                    .pulse
                    .fix_time(&report, now_us)
                    .filter(|time| self.last_timestamp.is_none_or(|previous| *time > previous));
                let timestamp_us = capture.unwrap_or(now_us);
                self.last_timestamp = Some(timestamp_us);
                emit(Ok(Event::Fix(GnssFix {
                    sequence: self.sequence,
                    timestamp_us,
                    is_capture_time: capture.is_some(),
                    receiver_utc_ms: report.receiver_utc_ms,
                    latitude_deg: report.latitude_deg,
                    longitude_deg: report.longitude_deg,
                    altitude_m: report.altitude_m,
                    velocity_ned_mps: report.velocity_ned_mps,
                    speed_mps: report.speed_mps,
                    course_rad: report.course_rad,
                    quality: report.quality.map(|quality| FixQuality {
                        satellites_used: quality.satellites_used,
                        horizontal_accuracy_m: quality.horizontal_accuracy_m,
                        vertical_accuracy_m: quality.vertical_accuracy_m,
                        speed_accuracy_mps: quality.speed_accuracy_mps,
                        position_dop: quality.position_dop,
                        satellites: quality.satellites.map(|status| SatelliteStatus {
                            visible: status.visible,
                            tracked: status.tracked,
                            mean_cn0_db_hz: status.mean_cn0_db_hz,
                            age_ms: status.age_ms,
                        }),
                    }),
                })));
            })
            .map_err(map_error)
    }
}

/// One report epoch with independent position and time delivery. A position
/// can improve from no fix to fix at the same epoch, but never regress.
#[derive(Clone, Copy)]
struct Epoch {
    ms: u64,
    position: Position,
    time: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    Unreported,
    NoFix,
    Fix,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    NoFix,
    Fix,
    Time,
}

#[derive(Default)]
struct Freshness {
    current: Option<Epoch>,
    established: bool,
    cold_jump: bool,
}

impl Freshness {
    fn admit<R: Protocol>(&mut self, ms: u64, kind: Kind) -> bool {
        let period = R::EPOCH_PERIOD_MS;
        if period.is_some_and(|period| ms >= period) {
            return false;
        }
        let next = Epoch {
            ms,
            position: Position::Unreported,
            time: false,
        };
        let epoch = self.current.get_or_insert(next);
        if epoch.ms != ms {
            if !advances(epoch.ms, ms, period) {
                // A cold receiver can change from uptime to a GNSS time
                // estimate more than half a week ahead. Before its first
                // valid fix or resolved UTC, admit this jump once. The
                // first resolved UTC can also correct a provisional epoch
                // backwards. Neither exception applies to an established
                // stream.
                if self.established || period.is_none() {
                    return false;
                }
                if kind != Kind::Time {
                    if self.cold_jump || ms < epoch.ms {
                        return false;
                    }
                    self.cold_jump = true;
                }
            }
            *epoch = next;
        }
        match kind {
            Kind::NoFix if epoch.position == Position::Unreported => {
                epoch.position = Position::NoFix;
            }
            Kind::Fix if epoch.position != Position::Fix => {
                epoch.position = Position::Fix;
                self.established = true;
            }
            Kind::Time if !epoch.time => {
                epoch.time = true;
                self.established = true;
            }
            _ => return false,
        }
        true
    }
}

/// Compare wrapped epochs within half a period, including week rollover.
/// An exact half-period difference is ambiguous and cannot establish order.
fn advances(previous: u64, ms: u64, period: Option<u64>) -> bool {
    let Some(period) = period else {
        return ms > previous;
    };
    let distance = if ms >= previous {
        ms - previous
    } else {
        period - (previous - ms)
    };
    distance != 0 && distance < period.div_ceil(2)
}

fn constellation(value: peripheral::gnss::Constellation) -> Constellation {
    use peripheral::gnss::Constellation as Raw;
    match value {
        Raw::Gps => Constellation::Gps,
        Raw::Galileo => Constellation::Galileo,
        Raw::Beidou => Constellation::Beidou,
        Raw::Glonass => Constellation::Glonass,
        Raw::Sbas => Constellation::Sbas,
        Raw::Qzss => Constellation::Qzss,
        Raw::Navic => Constellation::Navic,
        Raw::Other => Constellation::Other,
    }
}

pub(crate) fn map_error(error: peripheral::gnss::Error) -> DeviceError {
    match error {
        peripheral::gnss::Error::Io => DeviceError::Io,
        peripheral::gnss::Error::Timeout => DeviceError::Timeout,
        peripheral::gnss::Error::InvalidData | peripheral::gnss::Error::NoFix => {
            DeviceError::InvalidData
        }
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
