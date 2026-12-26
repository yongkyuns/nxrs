//! Experimental wearable activity and pulse processing in caller task context.
#![forbid(unsafe_code)]

mod activity;
mod pulse;

/// Source data or processing state cannot support a current estimate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    Invalid,
    Gap,
    WarmingUp,
    Motion,
    MotionUnknown,
    NoSignal,
    Stale,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Observation<T> {
    pub timestamp_us: u64,
    pub value: Result<T, Unavailable>,
}

/// Steps detected since construction. The count excludes unobserved periods
/// and is an experimental activity estimate; gaps count lost continuity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Activity {
    pub observed_steps: u32,
    pub moving: bool,
    pub gaps: u32,
}

/// A single selected optical channel, with native ADC units or replay signal
/// units. A missing or invalid optical sample carries `None` rather than zero.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PulseInput {
    pub sequence: u64,
    pub timestamp_us: u64,
    pub sample_interval_us: u32,
    pub value: Option<f32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub activity: Option<Observation<Activity>>,
    pub pulse_bpm: Option<Observation<u16>>,
    pub skin_temperature_c: Option<Observation<f32>>,
}

/// Synchronous, fixed-storage processing. The caller owns acquisition, ordered
/// delivery, recording, and the decision to publish a latest snapshot.
#[derive(Default)]
pub struct Health {
    activity: activity::Estimator,
    pulse: pulse::Estimator,
    latest: Snapshot,
}

impl Health {
    /// Process the acceleration component of a captured 25–50 Hz IMU sample.
    /// Gyroscope values are neither used nor inferred here.
    pub fn imu(&mut self, sample: imu::ImuSample) -> Observation<Activity> {
        let observation = self.activity.update(sample);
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
        .map(|activity| activity.moving);
        let observation = self.pulse.update(sample, motion);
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
        self.pulse = pulse::Estimator::default();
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
        let mut pulse_bpm = fresh(self.latest.pulse_bpm, now_us, PULSE_AGE_US);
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
const PULSE_AGE_US: u64 = 200_000;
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
