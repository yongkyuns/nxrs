use crate::PpsTime;
use std::time::{Duration, Instant};

impl PpsTime {
    /// Recover the pulse's local instant within the same continuous boot
    /// epoch. The duration bounds clock conversion only; receiver timing
    /// and GPIO interrupt latency require separate budgets.
    pub fn local_instant(self) -> Option<(Instant, Duration)> {
        acquisition::capture_instant(self.timestamp_us)
    }
}
