//! Cooperative skin-temperature observation on the watch owner's wait point.
use std::time::{Duration, Instant};
use temperature::{Device, DeviceError, Progress, Retirement, Session};

const INTERVAL: Duration = Duration::from_secs(1);
const FRESHNESS: Duration = Duration::from_secs(2);

pub(crate) struct Thermal<S> {
    session: Option<S>,
    next: Instant,
    request: Instant,
    converting: bool,
    retiring: bool,
    latest: Option<(i16, Instant)>,
}

pub(crate) fn start(device: &'static impl Device) -> Thermal<impl Session> {
    let session = match device.open() {
        Ok(session) => Some(session),
        Err(DeviceError::Unsupported) => None,
        Err(error) => {
            eprintln!("smartwatch temperature open: {error:?}");
            None
        }
    };
    let now = Instant::now();
    Thermal {
        session,
        next: now,
        request: now,
        converting: false,
        retiring: false,
        latest: None,
    }
}

impl<S: Session> Thermal<S> {
    pub(crate) fn reading(&mut self, now: Instant) -> (Option<i16>, Option<Instant>) {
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
                        eprintln!("smartwatch temperature sample: {error:?}");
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
    pub(crate) fn stop(&mut self) -> Option<Instant> {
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
                eprintln!("smartwatch temperature close: {error:?}");
                // The HAL quarantines the physical lease if disable failed.
                self.session = None;
                None
            }
        }
    }
}

fn valid_reading(sample: temperature::Sample) -> Option<(i16, Instant)> {
    let centi = (sample.temperature_c * 100.0).round();
    if !centi.is_finite() || !(f32::from(i16::MIN)..=f32::from(i16::MAX)).contains(&centi) {
        return None;
    }
    let (capture, uncertainty) = sample.local_instant()?;
    let expires = capture.checked_sub(uncertainty)?.checked_add(FRESHNESS)?;
    Some((centi as i16, expires))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temperature_retains_signed_centi_degrees_and_capture_expiry() {
        let captured = acquisition::monotonic_us();
        let sample = temperature::Sample {
            temperature_c: -0.5,
            timestamp_us: captured,
            timestamp_uncertainty_us: 16_000,
        };
        let now = Instant::now();
        let (centi, expires) = valid_reading(sample).expect("device clock capture");
        assert_eq!(centi, -50);
        assert!(expires <= now + FRESHNESS && expires >= now + Duration::from_millis(1900));
        assert!(valid_reading(temperature::Sample {
            temperature_c: f32::NAN,
            ..sample
        })
        .is_none());
    }
}
