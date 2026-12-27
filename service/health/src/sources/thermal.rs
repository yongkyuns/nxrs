//! Cooperative skin-temperature observation on the caller's wait point.
use std::time::{Duration, Instant};
use temperature::{Device, DeviceError, Progress, Retirement, Session};

const INTERVAL: Duration = Duration::from_secs(1);
const FRESHNESS: Duration = Duration::from_secs(2);

pub(super) struct Thermal<S> {
    session: Option<S>,
    next: Instant,
    request: Instant,
    converting: bool,
    retiring: bool,
    latest: Option<(f32, Instant)>,
    pub(super) fault: Option<DeviceError>,
    pub(super) retirement_fault: Option<DeviceError>,
}

pub(super) fn start(device: &'static impl Device) -> Thermal<impl Session> {
    let (session, fault) = match device.open() {
        Ok(session) => (Some(session), None),
        Err(DeviceError::Unsupported) => (None, None),
        Err(error) => (None, Some(error)),
    };
    let now = Instant::now();
    Thermal {
        session,
        next: now,
        request: now,
        converting: false,
        retiring: false,
        latest: None,
        fault,
        retirement_fault: None,
    }
}

impl<S: Session> Thermal<S> {
    pub(super) fn reading(&mut self, now: Instant) -> (Option<f32>, Option<Instant>) {
        if now >= self.next && self.session.is_some() {
            if self.retiring {
                self.stop();
            } else if let Some(session) = &mut self.session {
                if !self.converting {
                    self.request = now;
                    self.converting = true;
                }
                match session.sample() {
                    Ok(Progress::Pending(deadline)) => self.next = deadline,
                    Ok(Progress::Sample(sample)) => {
                        self.latest = valid_reading(sample);
                        self.converting = false;
                        self.next = self.request + INTERVAL;
                        if self.next <= now {
                            self.next = now + INTERVAL;
                        }
                    }
                    Err(error) => {
                        self.fault.get_or_insert(error);
                        self.stop();
                    }
                }
            }
        }
        self.latest = self.latest.filter(|(_, expires)| *expires > now);
        let next = self
            .session
            .as_ref()
            .map(|_| self.next)
            .into_iter()
            .chain(self.latest.map(|(_, expires)| expires))
            .min();
        (self.latest.map(|(value, _)| value), next)
    }

    /// Retain ownership through an uncertain or active conversion deadline.
    pub(super) fn stop(&mut self) -> Option<Instant> {
        self.retiring = true;
        self.latest = None;
        let session = self.session.as_mut()?;
        match session.close() {
            Ok(Retirement::Pending(deadline)) => {
                self.next = deadline;
                Some(deadline)
            }
            Ok(Retirement::Closed) => {
                self.session = None;
                None
            }
            Err(error) => {
                self.retirement_fault.get_or_insert(error);
                // The HAL quarantines the physical lease if disable failed.
                self.session = None;
                None
            }
        }
    }
}

fn valid_reading(sample: temperature::Sample) -> Option<(f32, Instant)> {
    if !sample.temperature_c.is_finite() {
        return None;
    }
    let (capture, uncertainty) = sample.local_instant()?;
    let expires = capture.checked_sub(uncertainty)?.checked_add(FRESHNESS)?;
    Some((sample.temperature_c, expires))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversion_and_retirement_faults_remain_observable() {
        struct Failed;
        impl Session for Failed {
            fn sample(&mut self) -> Result<Progress, DeviceError> {
                Err(DeviceError::Timeout)
            }
            fn close(&mut self) -> Result<Retirement, DeviceError> {
                Err(DeviceError::Io)
            }
        }
        let now = Instant::now();
        let mut thermal = Thermal {
            session: Some(Failed),
            next: now,
            request: now,
            converting: false,
            retiring: false,
            latest: None,
            fault: None,
            retirement_fault: None,
        };
        assert_eq!(thermal.reading(now), (None, None));
        assert_eq!(thermal.fault, Some(DeviceError::Timeout));
        assert_eq!(thermal.retirement_fault, Some(DeviceError::Io));
        assert_eq!(thermal.stop(), None);
        assert_eq!(thermal.fault, Some(DeviceError::Timeout));
        assert_eq!(thermal.retirement_fault, Some(DeviceError::Io));
    }

    #[test]
    fn temperature_retains_signed_degrees_and_capture_expiry() {
        let captured = imu::monotonic_us();
        let sample = temperature::Sample {
            temperature_c: -0.5,
            timestamp_us: captured,
            timestamp_uncertainty_us: 16_000,
        };
        let now = Instant::now();
        let (degrees, expires) = valid_reading(sample).expect("device clock capture");
        assert_eq!(degrees, -0.5);
        assert!(expires <= now + FRESHNESS && expires >= now + Duration::from_millis(1900));
        assert!(
            valid_reading(temperature::Sample {
                temperature_c: f32::NAN,
                ..sample
            })
            .is_none()
        );
    }
}
