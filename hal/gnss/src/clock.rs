use crate::PpsTime;
use std::time::{Duration, Instant};

impl PpsTime {
    /// Recover the pulse's local instant within the same continuous boot
    /// epoch. The returned duration bounds clock conversion only. The caller
    /// budgets receiver timing and GPIO interrupt latency separately.
    pub fn local_instant(self) -> Option<(Instant, Duration)> {
        let before = Instant::now();
        let now_us = acquisition::monotonic_us();
        let after = Instant::now();
        correlate(self.timestamp_us, now_us, before, after)
    }
}

fn correlate(
    edge_us: u64,
    now_us: u64,
    before: Instant,
    after: Instant,
) -> Option<(Instant, Duration)> {
    let age = Duration::from_micros(now_us.checked_sub(edge_us)?);
    let at = after.checked_sub(age)?;
    // The device read occurred inside this bracket. Edge and device tick
    // truncation together contribute at most one microsecond to their delta.
    let uncertainty = after
        .checked_duration_since(before)?
        .checked_add(Duration::from_micros(1))?;
    Some((at, uncertainty))
}

#[test]
fn delayed_callback_projects_back_to_the_pulse() {
    let before = Instant::now();
    let after = before + Duration::from_micros(6);
    let (at, bound) = correlate(1_000_000, 1_075_000, before, after).unwrap();
    assert_eq!(after - at, Duration::from_millis(75));
    assert_eq!(bound, Duration::from_micros(7));
    assert_eq!(correlate(2_000_000, 1_075_000, before, after), None);
}
