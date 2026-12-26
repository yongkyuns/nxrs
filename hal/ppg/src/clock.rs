//! Fit ordered samples to an observed device-clock window. The hardware
//! sample-counter word is deliberately not interpreted as elapsed time.
use crate::DeviceError;

#[derive(Clone, Copy)]
pub(crate) struct Anchor {
    pub index: usize,
    pub earliest_us: u64,
    pub latest_us: u64,
}

pub(crate) struct Plan {
    pub first_us: u64,
    pub step_us: u64,
    pub uncertainty_us: u32,
}

pub(crate) struct Clock {
    nominal_us: u32,
    next: u64,
    last: Option<u64>,
}

impl Clock {
    pub(crate) fn new(nominal_us: u32) -> Self {
        Self {
            nominal_us,
            next: 0,
            last: None,
        }
    }

    pub(crate) fn next(&self) -> u64 {
        self.next
    }

    pub(crate) fn plan(
        &self,
        count: usize,
        anchor: Anchor,
        observed_after_us: u64,
    ) -> Result<Plan, DeviceError> {
        if self.nominal_us == 0
            || anchor.index >= count
            || anchor.earliest_us > anchor.latest_us
            || anchor.latest_us > observed_after_us
        {
            return Err(DeviceError::Timing);
        }
        // Refuse rollover of the public session identity before any delivery.
        self.next
            .checked_add(count as u64)
            .ok_or(DeviceError::Gap)?;
        let nominal = u64::from(self.nominal_us);
        let index = anchor.index as u64;
        let (first, step) = if let Some(last) = self.last {
            let intervals = index + 1;
            let expected = last
                .checked_add(intervals * nominal)
                .ok_or(DeviceError::Timing)?;
            // Retain nominal cadence within the observation window. Otherwise
            // adjust this batch only; previous timestamps are never rewritten.
            let selected = expected.clamp(anchor.earliest_us, anchor.latest_us);
            let elapsed = selected.checked_sub(last).ok_or(DeviceError::Timing)?;
            let step = elapsed / intervals;
            if !(nominal / 2..=nominal * 3 / 2).contains(&step) || step == 0 {
                return Err(DeviceError::Timing);
            }
            (last.checked_add(step).ok_or(DeviceError::Timing)?, step)
        } else {
            let offset = index * nominal;
            let center = anchor.earliest_us + (anchor.latest_us - anchor.earliest_us) / 2;
            let selected = center.max(offset);
            if selected > anchor.latest_us {
                return Err(DeviceError::Timing);
            }
            (selected - offset, nominal)
        };
        let latest = first
            .checked_add((count as u64 - 1) * step)
            .ok_or(DeviceError::Timing)?;
        if latest > observed_after_us {
            return Err(DeviceError::Timing);
        }
        // Include observed anchor width and the largest cadence adjustment.
        let uncertainty = (anchor.latest_us - anchor.earliest_us)
            .saturating_add(step.abs_diff(nominal).saturating_mul(count as u64))
            .saturating_add(count as u64); // integer interpolation rounding
        Ok(Plan {
            first_us: first,
            step_us: step,
            uncertainty_us: u32::try_from(uncertainty).unwrap_or(u32::MAX),
        })
    }

    pub(crate) fn accepted(&mut self, timestamp_us: u64) {
        self.last = Some(timestamp_us);
        self.next += 1; // plan checked the whole batch before delivery.
    }
}

#[cfg(test)]
#[path = "../tests/clock/mod.rs"]
mod tests;
