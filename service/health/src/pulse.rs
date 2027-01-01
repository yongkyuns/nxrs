use super::{Cadence, MotionState, Observation, PulseInput, Unavailable};

const MIN_BEAT_US: u64 = 300_000;
const MAX_BEAT_US: u64 = 1_500_000;

/// Experimental pulse estimator consuming ordered optical intensity and motion evidence.
#[derive(Default)]
pub struct Pulse {
    cadence: Cadence,
    started_us: Option<u64>,
    baseline: f32,
    envelope: f32,
    previous: f32,
    previous_time_us: u64,
    rising: bool,
    last_peak_us: Option<u64>,
    intervals: [u32; 3],
    intervals_count: usize,
}

impl Pulse {
    pub(crate) fn clear_estimate(&mut self) {
        let cadence = std::mem::take(&mut self.cadence);
        *self = Self {
            cadence,
            ..Self::default()
        };
    }

    /// Process one ordered optical sample using qualified motion evidence.
    pub fn sample(&mut self, sample: PulseInput, motion: MotionState) -> Observation<u16> {
        let value = self.process(sample, motion);
        if matches!(
            value,
            Err(Unavailable::Gap
                | Unavailable::Invalid
                | Unavailable::Motion
                | Unavailable::MotionUnknown)
        ) {
            // Keep cadence tracking while removing estimates from the interrupted segment.
            self.clear_estimate();
        }
        Observation {
            timestamp_us: sample.timestamp_us,
            value,
        }
    }

    fn process(&mut self, sample: PulseInput, motion: MotionState) -> Result<u16, Unavailable> {
        let period = sample.sample_interval_us;
        // A nominal 25 Hz divider may produce a slightly longer period
        // (for example 1,311 cycles of a 32,768 Hz clock).
        if !(15_625..=40_010).contains(&period) {
            return Err(Unavailable::Invalid);
        }
        self.cadence
            .observe(sample.sequence, sample.timestamp_us, period)?;
        match motion {
            MotionState::Moving => return Err(Unavailable::Motion),
            MotionState::Unknown => return Err(Unavailable::MotionUnknown),
            MotionState::Stationary => {}
        }
        let value = sample
            .value
            .filter(|value| value.is_finite() && value.abs() <= 1_000_000.0)
            .ok_or(Unavailable::Invalid)?;
        let Some(started) = self.started_us else {
            self.started_us = Some(sample.timestamp_us);
            self.baseline = value;
            self.previous_time_us = sample.timestamp_us;
            return Err(Unavailable::WarmingUp);
        };

        self.baseline += (value - self.baseline) * (period as f32 / 500_000.0);
        let filtered = value - self.baseline;
        self.envelope += (filtered.abs() - self.envelope) * (period as f32 / 500_000.0);

        // Detect a local positive maximum relative to the running envelope.
        // Only candidate spacing and regularity are used as signal checks.
        if sample.timestamp_us - started >= 500_000
            && self.rising
            && filtered <= self.previous
            && self.previous > self.envelope * 0.5
            && self.previous > f32::EPSILON
        {
            self.peak(self.previous_time_us);
        }
        self.rising = filtered > self.previous;
        self.previous = filtered;
        self.previous_time_us = sample.timestamp_us;

        if self
            .last_peak_us
            .is_none_or(|peak| sample.timestamp_us - peak > MAX_BEAT_US)
        {
            self.intervals_count = 0;
            return Err(if sample.timestamp_us - started > MAX_BEAT_US {
                Unavailable::NoSignal
            } else {
                Unavailable::WarmingUp
            });
        }
        if self.intervals_count != self.intervals.len() {
            return Err(Unavailable::WarmingUp);
        }
        let sum: u32 = self.intervals.iter().sum();
        let mean = sum / self.intervals.len() as u32;
        if self
            .intervals
            .iter()
            .any(|interval| interval.abs_diff(mean) > mean / 5)
        {
            return Err(Unavailable::NoSignal);
        }
        Ok(((60_000_000 + mean / 2) / mean) as u16)
    }

    fn peak(&mut self, timestamp_us: u64) {
        if let Some(previous) = self.last_peak_us {
            let interval = timestamp_us - previous;
            if interval < MIN_BEAT_US {
                return;
            }
            if interval > MAX_BEAT_US {
                self.intervals_count = 0;
            } else {
                self.intervals.rotate_left(1);
                self.intervals[2] = interval as u32;
                self.intervals_count = (self.intervals_count + 1).min(self.intervals.len());
            }
        }
        self.last_peak_us = Some(timestamp_us);
    }
}
