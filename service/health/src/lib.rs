//! Estimate experimental wearable activity and pulse in the caller's task.
//!
//! [`ActivityTracker`] consumes motion observations and [`Pulse`] processes
//! optical observations with motion evidence. The `sources` feature
//! integrates timestamped sensor sources. Estimates carry timestamps and
//! explicit [`Unavailable`] reasons so missing or stale inputs cannot appear
//! as fresh measurements. This library provides experimental wellness
//! processing.
#![forbid(unsafe_code)]

mod activity;
mod pulse;
#[cfg(feature = "sources")]
pub mod sources;
pub use activity::ActivityTracker;
pub use pulse::Pulse;

/// Source data or processing state cannot support a current estimate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    /// The observation or its timestamp is invalid.
    Invalid,
    /// Input sample continuity was broken.
    Gap,
    /// Insufficient valid history for a current estimate.
    WarmingUp,
    /// Movement prevents the estimate from being admitted.
    Motion,
    /// Available motion evidence cannot establish stationary operation.
    MotionUnknown,
    /// Optical or other sensor signal is insufficient.
    NoSignal,
    /// The observation has exceeded its freshness window.
    Stale,
}

/// Timestamped successful estimate or explicit unavailability.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Observation<T> {
    /// Observation time in microseconds on the shared device clock.
    pub timestamp_us: u64,
    /// Estimated value or reason it is unavailable.
    pub value: Result<T, Unavailable>,
}

/// Steps detected since construction. The count excludes unobserved periods
/// and is an experimental activity estimate; gaps count lost continuity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Activity {
    /// Detected steps since tracker construction, excluding unobserved intervals.
    pub observed_steps: u32,
    /// Whether the activity estimator reports movement.
    pub moving: bool,
    /// Number of detected input continuity gaps.
    pub gaps: u32,
}

/// Motion evidence for one optical observation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MotionState {
    /// Sufficient continuous stationary evidence.
    Stationary,
    /// Movement was observed within the relevant interval.
    Moving,
    /// Motion evidence is absent, invalid or stale.
    #[default]
    Unknown,
}

/// A compact latest-value view of continuous stationary observations. Retains
/// no raw acceleration or optical samples and can cross acquisition owners.
#[derive(Clone, Copy, Debug, Default)]
pub struct MotionWindow {
    last: Option<Observation<Activity>>,
    stationary_since_us: Option<u64>,
}

impl MotionWindow {
    /// Update stationary evidence from a timestamped activity estimate.
    pub fn observe(&mut self, observation: Observation<Activity>) {
        if self
            .last
            .is_some_and(|last| observation.timestamp_us <= last.timestamp_us)
        {
            self.clear();
            return;
        }
        let continuous = self.last.is_some_and(|previous| {
            let elapsed = observation.timestamp_us.checked_sub(previous.timestamp_us);
            let valid = matches!((previous.value, observation.value), (Ok(a), Ok(b))
                if !a.moving && !b.moving && a.gaps == b.gaps);
            valid && elapsed.is_some_and(|time| time > 0 && time <= ACTIVITY_MAX_AGE_US)
        });
        self.stationary_since_us = match observation.value {
            Ok(activity) if !activity.moving => {
                if continuous {
                    self.stationary_since_us.or(Some(observation.timestamp_us))
                } else {
                    Some(observation.timestamp_us)
                }
            }
            _ => None,
        };
        self.last = Some(observation);
    }

    /// Clear previous activity and stationary interval evidence.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Identity of this uninterrupted stationary observation interval.
    pub fn stationary_since_us(self) -> Option<u64> {
        self.stationary_since_us
    }

    /// Admit the complete estimated optical time interval only when it starts
    /// after continuous stationary evidence and ends within its freshness
    /// limit. A later movement/invalid observation suppresses older estimates.
    pub fn motion_at(self, timestamp_us: u64, uncertainty_us: u32) -> MotionState {
        let uncertainty_us = u64::from(uncertainty_us);
        let Some((earliest, latest)) = timestamp_us
            .checked_sub(uncertainty_us)
            .zip(timestamp_us.checked_add(uncertainty_us))
        else {
            return MotionState::Unknown;
        };
        let Some(last) = self.last else {
            return MotionState::Unknown;
        };
        if latest > last.timestamp_us.saturating_add(ACTIVITY_MAX_AGE_US) {
            return MotionState::Unknown;
        }
        match last.value {
            Ok(activity) if activity.moving => MotionState::Moving,
            Ok(_)
                if self
                    .stationary_since_us
                    .is_some_and(|since| earliest >= since) =>
            {
                MotionState::Stationary
            }
            _ => MotionState::Unknown,
        }
    }
}

/// A single selected optical channel, with native ADC units or replay signal
/// units. A missing or invalid optical sample carries `None` rather than zero.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PulseInput {
    /// Optical sample sequence within its acquisition stream.
    pub sequence: u64,
    /// Optical sample time on the shared monotonic clock, in microseconds.
    pub timestamp_us: u64,
    /// Nominal optical sampling interval in microseconds.
    pub sample_interval_us: u32,
    /// Relative optical intensity, or `None` when the source cannot supply a valid value.
    pub value: Option<f32>,
}

/// Latest timestamped experimental wearable estimates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// Current activity observation, when available.
    pub activity: Option<Observation<Activity>>,
    /// Current pulse estimate in beats per minute, when available.
    pub pulse_bpm: Option<Observation<u16>>,
    /// Current local skin-contact temperature estimate in degrees Celsius, when available.
    pub skin_temperature_c: Option<Observation<f32>>,
}

/// Synchronous, fixed-storage processing. The caller owns acquisition, ordered
/// delivery, recording, and the decision to publish a latest snapshot.
#[derive(Default)]
pub struct Health {
    activity: ActivityTracker,
    pulse: Pulse,
    latest: Snapshot,
}

impl Health {
    /// Process the acceleration component of a captured 25–50 Hz IMU sample.
    /// Gyroscope values are neither used nor inferred here.
    pub fn imu(&mut self, sample: imu::ImuSample) -> Observation<Activity> {
        let observation = self.activity.sample(sample);
        store(&mut self.latest.activity, observation);
        match observation.value {
            Ok(activity) if !activity.moving => {}
            Ok(_) => self.invalidate_pulse(Unavailable::Motion),
            Err(_) => self.invalidate_pulse(Unavailable::MotionUnknown),
        }
        observation
    }

    /// Process one green optical channel at 25–64 Hz, using a recent activity
    /// observation on the same device clock. No estimate is emitted during motion.
    pub fn pulse(&mut self, sample: PulseInput) -> Observation<u16> {
        let motion = fresh(
            self.latest.activity,
            sample.timestamp_us,
            ACTIVITY_MAX_AGE_US,
        )
        .and_then(|observation| observation.value.ok())
        .map_or(MotionState::Unknown, |activity| {
            if activity.moving {
                MotionState::Moving
            } else {
                MotionState::Stationary
            }
        });
        let observation = self.pulse.sample(sample, motion);
        store(&mut self.latest.pulse_bpm, observation);
        observation
    }

    /// Preserve a skin-contact sensor's temperature or explicit missing data.
    /// The physical reading is not an estimate of core body temperature.
    pub fn skin_temperature(
        &mut self,
        timestamp_us: u64,
        temperature_c: Option<f32>,
    ) -> Observation<f32> {
        let value = if self
            .latest
            .skin_temperature_c
            .is_some_and(|previous| timestamp_us <= previous.timestamp_us)
        {
            Err(Unavailable::Gap)
        } else {
            temperature_c
                .filter(|value| value.is_finite())
                .ok_or(Unavailable::Invalid)
        };
        let observation = Observation {
            timestamp_us,
            value,
        };
        store(&mut self.latest.skin_temperature_c, observation);
        observation
    }

    /// A terminated or disconnected source has no current activity or usable
    /// motion information. A subsequent acquisition starts a new cadence.
    pub fn imu_stopped(&mut self, timestamp_us: u64) {
        self.activity.interrupt();
        store(
            &mut self.latest.activity,
            Observation {
                timestamp_us,
                value: Err(Unavailable::Gap),
            },
        );
        self.invalidate_pulse(Unavailable::MotionUnknown);
    }

    /// Retire an optical source without retaining its previous estimate.
    pub fn pulse_stopped(&mut self, timestamp_us: u64) {
        self.pulse = Pulse::default();
        store(
            &mut self.latest.pulse_bpm,
            Observation {
                timestamp_us,
                value: Err(Unavailable::Gap),
            },
        );
    }

    fn invalidate_pulse(&mut self, reason: Unavailable) {
        self.pulse.clear_estimate();
        if let Some(pulse) = self.latest.pulse_bpm.as_mut() {
            pulse.value = Err(reason);
        }
    }

    /// Latest coherent view on the shared monotonic device clock. Each field
    /// retains its own observation time and expires independently.
    pub fn latest(&self, now_us: u64) -> Snapshot {
        let activity = fresh(self.latest.activity, now_us, ACTIVITY_MAX_AGE_US);
        let mut pulse_bpm = fresh(self.latest.pulse_bpm, now_us, PULSE_MAX_AGE_US);
        if let Some(pulse) = pulse_bpm.as_mut() {
            if pulse.value.is_ok() {
                pulse.value = match activity.and_then(|value| value.value.ok()) {
                    Some(activity) if activity.moving => Err(Unavailable::Motion),
                    Some(_) => pulse.value,
                    None => Err(Unavailable::MotionUnknown),
                };
            }
        }
        Snapshot {
            activity,
            pulse_bpm,
            skin_temperature_c: fresh(self.latest.skin_temperature_c, now_us, TEMP_AGE_US),
        }
    }
}

/// Maximum age of a capture-time activity observation on the device clock.
pub const ACTIVITY_MAX_AGE_US: u64 = 200_000;
/// Maximum age of the published pulse estimate in microseconds.
pub const PULSE_MAX_AGE_US: u64 = 200_000;
const TEMP_AGE_US: u64 = 15_000_000;

fn store<T: Copy>(latest: &mut Option<Observation<T>>, observation: Observation<T>) {
    if let Some(previous) = latest.as_mut() {
        if observation.timestamp_us < previous.timestamp_us {
            previous.value = Err(Unavailable::Gap);
            return;
        }
    }
    *latest = Some(observation);
}

fn fresh<T: Copy>(
    observation: Option<Observation<T>>,
    now_us: u64,
    maximum_age: u64,
) -> Option<Observation<T>> {
    observation.map(|mut observation| {
        if now_us
            .checked_sub(observation.timestamp_us)
            .is_none_or(|age| age > maximum_age)
        {
            observation.value = Err(Unavailable::Stale);
        }
        observation
    })
}

#[derive(Default)]
struct Cadence(Option<(u64, u64, u32)>);

impl Cadence {
    fn observe(
        &mut self,
        sequence: u64,
        timestamp_us: u64,
        period_us: u32,
    ) -> Result<(), Unavailable> {
        let mut result = Ok(());
        if let Some((previous_sequence, previous_time, previous_period)) = self.0 {
            if sequence <= previous_sequence || timestamp_us <= previous_time {
                return Err(Unavailable::Gap);
            }
            let elapsed = timestamp_us - previous_time;
            if previous_sequence.checked_add(1) != Some(sequence)
                || previous_period != period_us
                || elapsed < u64::from(period_us / 2)
                || elapsed > u64::from(period_us) * 3 / 2
            {
                result = Err(Unavailable::Gap);
            }
        }
        self.0 = Some((sequence, timestamp_us, period_us));
        result
    }
}

#[cfg(test)]
mod motion_tests {
    use super::*;

    fn activity(timestamp_us: u64, moving: bool, gaps: u32) -> Observation<Activity> {
        Observation {
            timestamp_us,
            value: Ok(Activity {
                observed_steps: 0,
                moving,
                gaps,
            }),
        }
    }

    #[test]
    fn motion_window_requires_the_full_capture_interval_and_continuity() {
        let mut window = MotionWindow::default();
        window.observe(activity(100_000, false, 0));
        window.observe(activity(140_000, false, 0));
        assert_eq!(window.motion_at(120_000, 20_000), MotionState::Stationary);
        assert_eq!(window.motion_at(119_999, 20_000), MotionState::Unknown);
        assert_eq!(window.motion_at(320_001, 20_000), MotionState::Unknown);
        window.observe(activity(180_000, true, 0));
        assert_eq!(window.motion_at(160_000, 20_000), MotionState::Moving);
        window.observe(activity(220_000, false, 0));
        assert_eq!(window.stationary_since_us(), Some(220_000));
        assert_eq!(window.motion_at(220_000, 20_000), MotionState::Unknown);
        window.observe(activity(260_000, false, 1));
        assert_eq!(window.stationary_since_us(), Some(260_000));
        window.clear();
        assert_eq!(window.motion_at(300_000, 20_000), MotionState::Unknown);
    }
}
