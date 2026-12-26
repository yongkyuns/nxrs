//! Ordered pulse processing directly on the selected optical acquisition task.
use super::OpticalFault;
use crate::{MotionState, MotionWindow, PULSE_MAX_AGE_US, Pulse, PulseInput};
use messaging::latest;
use ppg::{Device, Event, Fault, JoinError, Session};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Unavailable,
    Fault(Fault),
    Current {
        bpm: u16,
        segment: u64,
        expires: Instant,
    },
}

impl View {
    fn bpm(self, now: Instant) -> Option<(u16, u64)> {
        match self {
            Self::Current {
                bpm,
                segment,
                expires,
            } if now < expires => Some((bpm, segment)),
            _ => None,
        }
    }

    fn deadline(self, now: Instant) -> Option<Instant> {
        match self {
            Self::Current { expires, .. } if now < expires => Some(expires),
            _ => None,
        }
    }
}

struct Processor {
    pulse: Pulse,
    motion: latest::Reader<MotionWindow>,
    publisher: latest::Publisher<View, 1>,
    previous: View,
    segment: Option<u64>,
}

impl Processor {
    fn record(
        &mut self,
        event: Event,
        now: Instant,
        capture: impl FnOnce(ppg::Sample) -> Option<(Instant, Duration)>,
    ) -> bool {
        if matches!(self.previous, View::Fault(_)) {
            return false;
        }
        let view = match event {
            Event::Sample(sample) => {
                let expires = capture(sample).and_then(|(captured, uncertainty)| {
                    captured
                        .checked_sub(uncertainty)?
                        .checked_add(Duration::from_micros(PULSE_MAX_AGE_US))
                });
                let window = self.motion.read();
                let segment = window.stationary_since_us();
                if segment != self.segment {
                    // Latest-value transport may coalesce an entire movement
                    // transition. A new stationary segment never inherits BPM.
                    self.pulse = Pulse::default();
                    self.segment = segment;
                }
                let motion = expires.map_or(MotionState::Unknown, |_| {
                    window.motion_at(sample.timestamp_us, sample.timestamp_uncertainty_us)
                });
                let intensity = sample.relative_intensity;
                let pulse = self.pulse.sample(
                    PulseInput {
                        sequence: sample.sequence,
                        timestamp_us: sample.timestamp_us,
                        sample_interval_us: sample.sample_interval_us,
                        value: (intensity > 0.0 && intensity < 1.0).then_some(intensity),
                    },
                    motion,
                );
                pulse.value.ok().zip(expires).zip(segment).map_or(
                    View::Unavailable,
                    |((bpm, expires), segment)| View::Current {
                        bpm,
                        segment,
                        expires,
                    },
                )
            }
            Event::Failed(fault) => View::Fault(fault),
        };
        let changed = self.previous.bpm(now) != view.bpm(now) || matches!(view, View::Fault(_));
        self.publisher.publish(view);
        self.previous = view;
        changed
    }
}

pub(super) struct Optical<S> {
    running: Option<(S, latest::Reader<View>)>,
    pub(super) fault: Option<OpticalFault>,
}

pub(super) fn start(
    device: &'static impl Device,
    motion: latest::Reader<MotionWindow>,
    mut wake: impl FnMut() + Send + 'static,
) -> Optical<impl Session> {
    let (publisher, [reader]) = latest::channel(View::Unavailable);
    let mut processor = Processor {
        pulse: Pulse::default(),
        motion,
        publisher,
        previous: View::Unavailable,
        segment: None,
    };
    let (running, fault) = match device.open(move |event| {
        if processor.record(event, Instant::now(), ppg::Sample::local_instant) {
            wake();
        }
        Ok(())
    }) {
        Ok((session, _)) => (Some((session, reader)), None),
        Err(ppg::DeviceError::Unsupported) => (None, None),
        Err(error) => (None, Some(OpticalFault::Open(error))),
    };
    Optical { running, fault }
}

impl<S: Session> Optical<S> {
    pub(super) fn is_quiescent(&self) -> bool {
        self.running.is_none()
    }

    pub(super) fn reading(&mut self, now: Instant) -> (Option<(u16, u64)>, Option<Instant>) {
        let Some((session, reader)) = self.running.as_mut() else {
            return (None, None);
        };
        let view = reader.read();
        if let View::Fault(fault) = view {
            self.fault.get_or_insert(OpticalFault::Capture(fault));
        }
        if session.is_finished() || matches!(view, View::Fault(_)) {
            return match self.stop() {
                Err(JoinError::Pending) => (None, Some(now + super::activity::RETIRE_RETRY)),
                Err(JoinError::Fault(_)) | Ok(()) => (None, None),
            };
        }
        (view.bpm(now), view.deadline(now))
    }

    pub(super) fn stop(&mut self) -> Result<(), JoinError> {
        let Some((session, _)) = self.running.as_mut() else {
            return Ok(());
        };
        let _ = session.request_stop();
        let result = session.join();
        if let Err(JoinError::Fault(fault)) = result {
            // The joined HAL fault includes capture and retirement causes.
            self.fault = Some(OpticalFault::Capture(fault));
        }
        if result != Err(JoinError::Pending) {
            self.running = None;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Activity, Observation};

    #[test]
    fn joined_optical_fault_is_retained_after_the_session_finishes() {
        struct Failed(Fault);
        impl Session for Failed {
            fn request_stop(&mut self) -> Result<(), ppg::DeviceError> {
                Ok(())
            }
            fn is_finished(&self) -> bool {
                true
            }
            fn join(&mut self) -> Result<(), JoinError> {
                Err(JoinError::Fault(self.0))
            }
        }
        let fault = Fault {
            next_sequence: Some(7),
            capture: Some(ppg::DeviceError::Gap),
            retirement: Some(ppg::DeviceError::Io),
        };
        let (_publisher, [reader]) = latest::channel(View::Unavailable);
        let mut optical = Optical {
            running: Some((Failed(fault), reader)),
            fault: None,
        };
        assert_eq!(optical.reading(Instant::now()), (None, None));
        assert!(optical.is_quiescent());
        assert_eq!(optical.fault, Some(OpticalFault::Capture(fault)));
        assert_eq!(optical.stop(), Ok(()));
        assert_eq!(optical.fault, Some(OpticalFault::Capture(fault)));
    }

    fn motion(timestamp_us: u64, moving: bool) -> Observation<Activity> {
        Observation {
            timestamp_us,
            value: Ok(Activity {
                observed_steps: 0,
                moving,
                gaps: 0,
            }),
        }
    }

    fn sample(sequence: u64, timestamp_us: u64, value: f32) -> Event {
        Event::Sample(ppg::Sample {
            sequence,
            timestamp_us,
            sample_interval_us: 20_000,
            timestamp_uncertainty_us: 20_000,
            timestamp_source: ppg::TimestampSource::Watermark,
            relative_intensity: value,
        })
    }

    #[test]
    fn optical_estimates_expire_and_cannot_cross_coalesced_motion_segments() {
        let (mut motion_tx, [motion_rx]) = latest::channel(MotionWindow::default());
        let (publisher, [mut reader]) = latest::channel(View::Unavailable);
        let mut processor = Processor {
            pulse: Pulse::default(),
            motion: motion_rx,
            publisher,
            previous: View::Unavailable,
            segment: None,
        };
        let start = Instant::now();
        let mut window = MotionWindow::default();
        let mut wakes = 0;
        for sequence in 0..300u64 {
            let time = 100_000 + sequence * 20_000;
            let now = start + Duration::from_micros(time);
            window.observe(motion(time - 40_000, false));
            motion_tx.publish(window);
            let radians = (sequence % 50) as f32 * std::f32::consts::TAU / 50.0;
            let value = 0.5 + 0.2 * radians.sin();
            wakes += usize::from(processor.record(sample(sequence, time, value), now, |_| {
                Some((now, Duration::from_millis(20)))
            }));
        }
        let now = start + Duration::from_micros(6_080_000);
        let live = reader.read();
        assert_eq!(live.bpm(now), Some((60, 60_000)));
        assert!(wakes < 10);
        assert_eq!(live.bpm(live.deadline(now).unwrap()), None);

        // The optical reader sees neither intermediate moving nor stale
        // publication. The new segment identity still clears its estimate.
        window.observe(motion(6_060_000, true));
        motion_tx.publish(window);
        window.observe(motion(6_080_000, false));
        motion_tx.publish(window);
        assert_eq!(window.stationary_since_us(), Some(6_080_000));
        assert_ne!(
            live.bpm(now).map(|(_, segment)| segment),
            window.stationary_since_us()
        );
        let next = start + Duration::from_micros(6_100_000);
        assert!(
            processor.record(sample(300, 6_100_000, 0.5), next, |_| Some((
                next,
                Duration::from_millis(20)
            )))
        );
        assert_eq!(reader.read().bpm(next), None);
    }
}
