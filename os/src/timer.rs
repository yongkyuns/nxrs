//! Operating-system periodic timer notifications.
use std::{io, time::Duration};

/// An owned periodic timer, backed by the selected operating system.
/// Dropping the timer releases its native resource. Late waits may coalesce
/// expirations; callers needing every expiration need a different contract.
pub struct PeriodicTimer(crate::platform::timer::Timer);

impl PeriodicTimer {
    /// Start a timer that first expires after `period` and repeats at that
    /// interval. Round positive sub-millisecond fractions up. The effective
    /// resolution depends on the target's clock and scheduler.
    pub fn start(period: Duration) -> io::Result<Self> {
        let milliseconds = i32::try_from(period.as_nanos().div_ceil(1_000_000))
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        if milliseconds == 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        crate::platform::timer::start(milliseconds).map(Self)
    }

    /// Block in the operating system until at least one expiration occurs.
    /// The caller owns the timer and can forward the observation in task context.
    pub fn wait(&mut self) -> io::Result<()> {
        self.0.wait()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_periods_are_rejected() {
        for period in [Duration::ZERO, Duration::MAX] {
            assert!(matches!(PeriodicTimer::start(period), Err(error)
                if error.kind() == io::ErrorKind::InvalidInput));
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn native_timer_waits_and_can_reopen() {
        for _ in 0..2 {
            let before = std::time::Instant::now();
            let mut timer = PeriodicTimer::start(Duration::from_millis(30)).unwrap();
            timer.wait().unwrap();
            timer.wait().unwrap();
            assert!(before.elapsed() >= Duration::from_millis(50));
        }
    }
}
