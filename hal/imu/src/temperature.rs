//! Optional die-temperature reads on the existing acquisition worker.
use crate::TemperatureReading;

#[derive(Default)]
pub(crate) struct Sampler {
    next_us: Option<u64>,
    sequence: u64,
}
impl Sampler {
    fn due(&mut self, start: u64) -> Option<u64> {
        const PERIOD_US: u64 = 1_000_000;
        let due = *self.next_us.get_or_insert(start.saturating_add(PERIOD_US));
        let elapsed = start.checked_sub(due)?;
        // Advance over missed slots without issuing a burst of reads. A skipped
        // deadline is visible as a temperature sequence gap in the recording.
        let slots = elapsed / PERIOD_US + 1;
        self.next_us = Some(due.saturating_add(slots.saturating_mul(PERIOD_US)));
        self.sequence = self.sequence.saturating_add(slots);
        Some(self.sequence)
    }

    pub(crate) fn read(
        &mut self,
        sensor: &mut impl peripheral::imu::Imu,
    ) -> Option<TemperatureReading> {
        let start = acquisition::monotonic_us();
        let sequence = self.due(start)?;
        let temperature_c = sensor.temperature_c().map_err(Into::into);
        Some(TemperatureReading {
            sequence,
            timestamp_us: start.midpoint(acquisition::monotonic_us()),
            temperature_c,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Sampler;

    #[test]
    fn missed_temperature_slots_advance_sequence_without_burst_reads() {
        let mut sampler = Sampler::default();
        assert_eq!(sampler.due(0), None);
        assert_eq!(sampler.due(999_999), None);
        assert_eq!(sampler.due(1_010_000), Some(1));
        assert_eq!(sampler.due(1_999_999), None);
        assert_eq!(sampler.due(2_000_000), Some(2));
        assert_eq!(sampler.due(4_100_000), Some(4));
        assert_eq!(sampler.due(4_200_000), None);
        assert_eq!(sampler.due(5_000_000), Some(5));
    }
}
