//! Fixed-size timing totals. Recording never allocates or writes to the console.

use std::time::Duration;

pub const PERIOD: Duration = Duration::from_millis(20);

#[derive(Clone, Copy, Debug, Default)]
pub struct Timing {
    pub samples: u64,
    total: Duration,
    min_ns: u64,
    max_ns: u64,
}

impl Timing {
    pub fn record(&mut self, elapsed: Duration) {
        let ns = u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX);
        self.min_ns = if self.samples == 0 {
            ns
        } else {
            self.min_ns.min(ns)
        };
        self.max_ns = self.max_ns.max(ns);
        self.total += elapsed;
        self.samples += 1;
    }

    pub fn total_seconds(&self) -> f64 {
        self.total.as_secs_f64()
    }

    pub fn min_us(&self) -> f64 {
        self.min_ns as f64 / 1_000.0
    }

    pub fn mean_us(&self) -> f64 {
        if self.samples == 0 {
            0.0
        } else {
            self.total.as_secs_f64() * 1_000_000.0 / self.samples as f64
        }
    }

    pub fn max_us(&self) -> f64 {
        self.max_ns as f64 / 1_000.0
    }
}

/// Advance the absolute release time, dropping expired releases. A slow tick
/// never earns a burst of catch-up calls. Equality admits the next release now.
pub fn next_release(release: Duration, finished: Duration) -> (Duration, u64) {
    let nominal = release + PERIOD;
    if finished <= nominal {
        return (nominal, 0);
    }
    let skipped = (finished - nominal).as_nanos().div_ceil(PERIOD.as_nanos());
    let next_ns = nominal.as_nanos() + skipped * PERIOD.as_nanos();
    // CLI runs are bounded by a u32 sample count; these conversions would need
    // hundreds of years of elapsed execution to overflow.
    (
        Duration::from_nanos(next_ns.try_into().expect("run duration overflow")),
        skipped.try_into().expect("release count overflow"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_releases_do_not_drift_with_work_time() {
        let mut release = Duration::ZERO;
        for tick in 1..100 {
            let (next, skipped) = next_release(release, release + Duration::from_millis(7));
            assert_eq!(next, PERIOD * tick);
            assert_eq!(skipped, 0);
            release = next;
        }
    }

    #[test]
    fn late_tick_drops_expired_releases_without_a_catch_up_burst() {
        assert_eq!(next_release(Duration::ZERO, PERIOD), (PERIOD, 0));
        assert_eq!(
            next_release(Duration::ZERO, PERIOD + Duration::from_nanos(1)),
            (PERIOD * 2, 1)
        );
        assert_eq!(
            next_release(Duration::ZERO, Duration::from_millis(67)),
            (Duration::from_millis(80), 3)
        );
        assert_eq!(
            next_release(PERIOD, Duration::from_millis(80)),
            (Duration::from_millis(80), 2)
        );
    }

    #[test]
    fn timing_preserves_first_sample_extremes_and_mean() {
        let mut timing = Timing::default();
        for us in [250, 100, 550] {
            timing.record(Duration::from_micros(us));
        }
        assert_eq!(timing.samples, 3);
        assert_eq!(timing.min_us(), 100.0);
        assert_eq!(timing.mean_us(), 300.0);
        assert_eq!(timing.max_us(), 550.0);
    }
}
