use super::{Activity, Cadence, Observation, Unavailable};

/// Stateful experimental step and movement estimation from motion samples.
#[derive(Default)]
pub struct ActivityTracker {
    cadence: Cadence,
    last_acceleration: Option<[f32; 3]>,
    energy: f32,
    armed: bool,
    last_step_us: Option<u64>,
    steps: u32,
    gaps: u32,
}

impl ActivityTracker {
    pub(super) fn interrupt(&mut self) {
        self.cadence = Cadence::default();
        self.clear_segment();
    }

    /// Consume one motion sample and report the current activity estimate or continuity
    /// failure.
    pub fn sample(&mut self, sample: imu::ImuSample) -> Observation<Activity> {
        let value = self.process(sample);
        if value.is_err() {
            self.clear_segment();
        }
        Observation {
            timestamp_us: sample.timestamp_us,
            value,
        }
    }

    fn clear_segment(&mut self) {
        self.last_acceleration = None;
        self.energy = 0.0;
        self.armed = false;
        self.last_step_us = None;
        self.gaps = self.gaps.saturating_add(1);
    }

    fn process(&mut self, sample: imu::ImuSample) -> Result<Activity, Unavailable> {
        let period = sample.sample_interval_us;
        if !(20_000..=40_000).contains(&period) || !sample.is_capture_time {
            return Err(Unavailable::Invalid);
        }
        self.cadence
            .observe(sample.sequence, sample.timestamp_us, period)?;
        let acceleration = sample.accel_mps2;
        if acceleration
            .iter()
            .any(|value| !value.is_finite() || value.abs() > 200.0)
        {
            return Err(Unavailable::Invalid);
        }
        // Squared magnitudes avoid a square root in this per-sample path.
        let magnitude = squared(acceleration);
        if let Some(previous) = self.last_acceleration {
            let delta = squared([
                acceleration[0] - previous[0],
                acceleration[1] - previous[1],
                acceleration[2] - previous[2],
            ]);
            self.energy += (delta - self.energy) * (period as f32 / 250_000.0);
        }
        self.last_acceleration = Some(acceleration);

        // Hysteresis about gravity, with a minimum interval between candidate
        // steps. The first sample only arms detection when it is below threshold.
        if magnitude < 10.2 * 10.2 {
            self.armed = true;
        } else if magnitude > 11.0 * 11.0 && self.armed {
            self.armed = false;
            if self
                .last_step_us
                .is_none_or(|last| sample.timestamp_us - last >= 300_000)
            {
                self.last_step_us = Some(sample.timestamp_us);
                self.steps = self.steps.saturating_add(1);
            }
        }
        Ok(Activity {
            observed_steps: self.steps,
            moving: self.energy > 0.25 || !(9.0 * 9.0..=10.6 * 10.6).contains(&magnitude),
            gaps: self.gaps,
        })
    }
}

fn squared(value: [f32; 3]) -> f32 {
    value[0] * value[0] + value[1] * value[1] + value[2] * value[2]
}
