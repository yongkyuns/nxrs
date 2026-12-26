//! Portable FIFO draining, timestamp mapping and bounded direct delivery.
use crate::{
    clock::{Anchor, Clock},
    DeviceError, Event, Sample, TimestampSource,
};
use peripheral::ppg::{AppliedConfig, Ppg};
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_SAMPLES: usize = 128;
const MAX_DRAINS: usize = 3;

#[derive(Clone, Copy)]
pub(crate) enum Wake {
    Interrupt { edge_us: u64 },
    Periodic,
}

pub(crate) struct Capture {
    config: AppliedConfig,
    clock: Clock,
    samples: [f32; MAX_SAMPLES],
}

impl Capture {
    pub(crate) fn new(config: AppliedConfig) -> Result<Self, DeviceError> {
        if config.sample_interval_us == 0 || config.delivery_interval_us < config.sample_interval_us
        {
            return Err(DeviceError::InvalidData);
        }
        Ok(Self {
            config,
            clock: Clock::new(config.sample_interval_us),
            samples: [0.0; MAX_SAMPLES],
        })
    }

    pub(crate) fn next_sequence(&self) -> u64 {
        self.clock.next()
    }

    /// Consume only known available data; never retry an empty wake in place.
    /// Complete all bounded readback before emitting a batch.
    pub(crate) fn drain<P: Ppg>(
        &mut self,
        source: &mut P,
        wake: Wake,
        stop: &AtomicBool,
        mut now_us: impl FnMut() -> u64,
        sink: &mut impl FnMut(Event) -> messaging::DeliveryResult<Event>,
    ) -> Result<usize, DeviceError> {
        let mut count = 0;
        let mut watermark = None;
        let mut bracket = (0, 0);
        let mut complete = false;
        for attempt in 0..MAX_DRAINS {
            if stop.load(Ordering::Acquire) {
                return Ok(0);
            }
            let batch = source.read_fifo(&mut now_us, &mut self.samples[count..])?;
            if batch.samples > MAX_SAMPLES - count
                || batch.observed_before_us > batch.observed_after_us
                || (attempt != 0 && batch.observed_before_us < bracket.1)
            {
                return Err(DeviceError::InvalidData);
            }
            if attempt == 0 {
                watermark = batch
                    .watermark_sample
                    .filter(|&index| index < batch.samples);
            }
            count += batch.samples;
            bracket = (batch.observed_before_us, batch.observed_after_us);
            if !batch.remaining {
                complete = true;
                break;
            }
            if count == MAX_SAMPLES {
                return Err(DeviceError::Gap);
            }
        }
        if !complete {
            return Err(DeviceError::Gap);
        }
        if count == 0 || stop.load(Ordering::Acquire) {
            return Ok(0);
        }
        let interval = u64::from(self.config.sample_interval_us);
        let (anchor, timing_source) = match wake {
            Wake::Interrupt { edge_us } => (
                Anchor {
                    index: watermark.ok_or(DeviceError::Timing)?,
                    earliest_us: edge_us.saturating_sub(interval),
                    latest_us: edge_us,
                },
                TimestampSource::Watermark,
            ),
            // The newest observed optical sample lies within a nominal
            // conversion period before the FIFO count observation.
            Wake::Periodic => (
                Anchor {
                    index: count - 1,
                    earliest_us: bracket.0.saturating_sub(interval),
                    latest_us: bracket.1,
                },
                TimestampSource::Periodic,
            ),
        };
        let plan = self.clock.plan(count, anchor, bracket.1)?;
        if self.samples[..count]
            .iter()
            .any(|value| !value.is_finite() || !(0.0..=1.0).contains(value))
        {
            return Err(DeviceError::InvalidData);
        }
        for (index, value) in self.samples[..count].iter().copied().enumerate() {
            if stop.load(Ordering::Acquire) {
                return Ok(index);
            }
            let timestamp_us = plan.first_us + index as u64 * plan.step_us;
            sink(Event::Sample(Sample {
                sequence: self.clock.next(),
                timestamp_us,
                sample_interval_us: self.config.sample_interval_us,
                timestamp_uncertainty_us: plan.uncertainty_us,
                timestamp_source: timing_source,
                relative_intensity: value,
            }))
            .map_err(|rejected| DeviceError::Delivery(rejected.error))?;
            self.clock.accepted(timestamp_us);
        }
        Ok(count)
    }
}

#[cfg(test)]
#[path = "../tests/capture/mod.rs"]
mod tests;
