use crate::ImuSample;
use std::time::{Duration, Instant};

impl ImuSample {
    /// Captured sample time on the caller's wait clock. Reception-timed data
    /// cannot establish capture age. The bound covers conversion, separately
    /// from sensor latency and the provider's capture-time uncertainty.
    pub fn local_instant(self) -> Option<(Instant, Duration)> {
        self.is_capture_time
            .then(|| acquisition::capture_instant(self.timestamp_us))
            .flatten()
    }
}
