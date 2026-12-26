use crate::{DeviceError, Progress, Retirement, Sample};
use peripheral::temperature::{Error, Temperature};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub(crate) struct Time {
    pub instant: Instant,
    pub us: u64,
}

impl Time {
    pub(crate) fn now() -> Self {
        Self {
            instant: Instant::now(),
            us: acquisition::monotonic_us(),
        }
    }
}

#[derive(Clone, Copy)]
enum State {
    New,
    Idle,
    Initializing(Instant),
    Converting {
        deadline: Instant,
        started_us: u64,
    },
    Failed {
        error: DeviceError,
        retire_after: Instant,
    },
    Closed,
}

pub(crate) struct Operation<S> {
    sensor: S,
    state: State,
}

impl<S: Temperature> Operation<S> {
    pub(crate) fn new(sensor: S) -> Self {
        Self {
            sensor,
            state: State::New,
        }
    }

    fn fail(&mut self, error: DeviceError, retire_after: Instant) -> Result<Progress, DeviceError> {
        self.state = State::Failed {
            error,
            retire_after,
        };
        Err(error)
    }

    pub(crate) fn sample(
        &mut self,
        mut now: impl FnMut() -> Time,
    ) -> Result<Progress, DeviceError> {
        let time = now();
        let timeout = Duration::from_micros(u64::from(S::CONVERSION_TIMEOUT_US));
        match self.state {
            State::Closed => return Err(DeviceError::Closed),
            State::Failed { error, .. } => return Err(error),
            State::Initializing(deadline) | State::Converting { deadline, .. }
                if time.instant < deadline =>
            {
                return Ok(Progress::Pending(deadline))
            }
            State::Converting { started_us, .. } => {
                let reading = self.sensor.try_read();
                let observed = now();
                let temperature_c = match reading {
                    Ok(Some(value)) if value.is_finite() => value,
                    Ok(Some(_)) => return self.fail(DeviceError::InvalidData, observed.instant),
                    Ok(None) => return self.fail(DeviceError::Timeout, observed.instant),
                    Err(error) => return self.fail(error.into(), observed.instant),
                };
                let Some(width) = observed.us.checked_sub(started_us) else {
                    return self.fail(DeviceError::InvalidData, observed.instant);
                };
                let Ok(uncertainty) = u32::try_from(width / 2 + 1) else {
                    return self.fail(DeviceError::InvalidData, observed.instant);
                };
                self.state = State::Idle;
                return Ok(Progress::Sample(Sample {
                    temperature_c,
                    timestamp_us: started_us + width / 2,
                    timestamp_uncertainty_us: uncertainty,
                }));
            }
            State::New | State::Initializing(_) => match self.sensor.initialize() {
                Ok(()) => self.state = State::Idle,
                Err(Error::Busy) if matches!(self.state, State::New) => {
                    let deadline = now().instant + timeout;
                    self.state = State::Initializing(deadline);
                    return Ok(Progress::Pending(deadline));
                }
                Err(Error::Busy) => return self.fail(DeviceError::Timeout, now().instant),
                Err(error) => return self.fail(error.into(), now().instant + timeout),
            },
            State::Idle => {}
        }
        let started_us = now().us;
        let result = self.sensor.start();
        // The conversion begins during the command transfer. Wait the full
        // bound after the transfer returns, including an uncertain write.
        let deadline = now().instant + timeout;
        if let Err(error) = result {
            return self.fail(error.into(), deadline);
        }
        self.state = State::Converting {
            deadline,
            started_us,
        };
        Ok(Progress::Pending(deadline))
    }

    pub(crate) fn close(&mut self, now: Instant) -> Result<Retirement, DeviceError> {
        match self.state {
            State::New | State::Closed => {
                self.state = State::Closed;
                return Ok(Retirement::Closed);
            }
            State::Initializing(deadline)
            | State::Converting { deadline, .. }
            | State::Failed {
                retire_after: deadline,
                ..
            } if now < deadline => {
                return Ok(Retirement::Pending(deadline));
            }
            _ => {}
        }
        self.abandon()?;
        Ok(Retirement::Closed)
    }

    /// An explicitly abandoned active conversion is disabled once. Failure
    /// quarantines the physical lease; no callback, worker or DMA owns memory.
    pub(crate) fn abandon(&mut self) -> Result<(), DeviceError> {
        let previous = core::mem::replace(&mut self.state, State::Closed);
        if !matches!(previous, State::New | State::Closed) {
            self.sensor.stop()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        busy: bool,
        read: Option<f32>,
        start_error: Option<Error>,
        initialized: u32,
        starts: u32,
        reads: u32,
        stops: u32,
    }
    impl Temperature for Fake {
        const CONVERSION_TIMEOUT_US: u32 = 30_000;
        fn initialize(&mut self) -> Result<(), Error> {
            self.initialized += 1;
            if core::mem::take(&mut self.busy) {
                Err(Error::Busy)
            } else {
                Ok(())
            }
        }
        fn start(&mut self) -> Result<(), Error> {
            self.starts += 1;
            self.start_error.map_or(Ok(()), Err)
        }
        fn try_read(&mut self) -> Result<Option<f32>, Error> {
            self.reads += 1;
            Ok(self.read)
        }
        fn stop(&mut self) -> Result<(), Error> {
            self.stops += 1;
            Ok(())
        }
    }

    #[test]
    fn conversion_waits_after_start_and_bounds_individual_timestamp() {
        let base = Instant::now();
        let at = |us| Time {
            instant: base + Duration::from_micros(us),
            us,
        };
        let mut times = [at(100_000), at(100_100), at(100_250)].into_iter();
        let mut op = Operation::new(Fake {
            read: Some(36.25),
            ..Fake::default()
        });
        let deadline = at(130_250).instant;
        assert_eq!(
            op.sample(|| times.next().unwrap()),
            Ok(Progress::Pending(deadline))
        );
        assert_eq!(op.sample(|| at(130_249)), Ok(Progress::Pending(deadline)));
        assert_eq!(op.sensor.reads, 0);
        let mut times = [at(130_250), at(130_400)].into_iter();
        let Progress::Sample(value) = op.sample(|| times.next().unwrap()).unwrap() else {
            panic!("missing conversion")
        };
        assert_eq!(value.temperature_c, 36.25);
        assert_eq!(value.timestamp_us, 115_250);
        assert_eq!(value.timestamp_uncertainty_us, 15_151);
        assert_eq!(op.sensor.initialized, 1);
        assert_eq!(op.sensor.starts, 1);
        assert_eq!(op.sensor.reads, 1);
        assert_eq!(op.close(at(130_400).instant), Ok(Retirement::Closed));
        assert_eq!(op.sensor.stops, 1);
    }

    #[test]
    fn startup_busy_and_uncertain_write_use_bounded_retirement() {
        let base = Instant::now();
        let at = |us| Time {
            instant: base + Duration::from_micros(us),
            us,
        };
        let mut op = Operation::new(Fake {
            busy: true,
            ..Fake::default()
        });
        assert_eq!(
            op.sample(|| at(0)),
            Ok(Progress::Pending(at(30_000).instant))
        );
        assert_eq!(
            op.sample(|| at(29_999)),
            Ok(Progress::Pending(at(30_000).instant))
        );
        assert_eq!(op.sensor.initialized, 1);
        assert_eq!(
            op.sample(|| at(30_000)),
            Ok(Progress::Pending(at(60_000).instant))
        );
        assert_eq!(op.sensor.initialized, 2);
        assert_eq!(
            op.close(at(59_999).instant),
            Ok(Retirement::Pending(at(60_000).instant))
        );
        assert_eq!(op.sensor.stops, 0);
        assert_eq!(op.close(at(60_000).instant), Ok(Retirement::Closed));
        assert_eq!(op.sensor.stops, 1);

        let mut op = Operation::new(Fake {
            start_error: Some(Error::Io),
            ..Fake::default()
        });
        assert_eq!(op.sample(|| at(0)), Err(DeviceError::Io));
        assert_eq!(op.sample(|| at(20_000)), Err(DeviceError::Io));
        assert_eq!(
            op.close(at(20_000).instant),
            Ok(Retirement::Pending(at(30_000).instant))
        );
        assert_eq!(op.close(at(30_000).instant), Ok(Retirement::Closed));
        assert_eq!(op.sensor.starts, 1);

        let mut op = Operation::new(Fake::default());
        assert_eq!(
            op.sample(|| at(0)),
            Ok(Progress::Pending(at(30_000).instant))
        );
        assert_eq!(op.sample(|| at(30_000)), Err(DeviceError::Timeout));
        assert_eq!(op.sample(|| at(60_000)), Err(DeviceError::Timeout));
        assert_eq!(op.sensor.reads, 1);
    }
}
