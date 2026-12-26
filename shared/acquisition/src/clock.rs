//! Convert acquisition timestamps to the caller's wait clock.
use std::time::{Duration, Instant};

/// Recover a capture instant in the same continuous boot epoch. The duration
/// bounds conversion only; physical capture uncertainty remains provider-owned.
/// Future or unrepresentable timestamps fail.
pub fn capture_instant(timestamp_us: u64) -> Option<(Instant, Duration)> {
    let before = Instant::now();
    let now_us = super::monotonic_us();
    let after = Instant::now();
    correlate(timestamp_us, now_us, before, after)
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
fn delayed_capture_keeps_its_physical_age() {
    let before = Instant::now();
    let after = before + Duration::from_micros(6);
    let (at, bound) = correlate(1_000_000, 1_075_000, before, after).unwrap();
    assert_eq!(after - at, Duration::from_millis(75));
    assert_eq!(bound, Duration::from_micros(7));
    assert_eq!(correlate(2_000_000, 1_075_000, before, after), None);
    let (old, _) = correlate(1_000_000, 2_630_000, before, after).unwrap();
    assert_eq!(after - old, Duration::from_millis(1630));
}
