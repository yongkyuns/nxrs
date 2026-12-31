//! One-shot and periodic timer notifications in task context.
#![deny(unsafe_code)]

use std::{io, marker::PhantomData, rc::Rc, time::Duration};

#[cfg(any(
    platform = "linux",
    platform = "macos",
    platform = "windows",
    platform = "mock"
))]
mod host;
mod platform;

/// Exclusive timer lifetime, owned by the task that starts it.
///
/// Keep callbacks short, nonblocking and allocation-free. Expirations may
/// coalesce when the callback executor is busy. Cancel from the owner task,
/// outside the callback; successful cancellation joins all pending work.
/// Register timers from their owning tasks, never from a callback.
pub struct Timer<F: Fn() + Send + Sync + 'static> {
    inner: platform::Timer<F>,
    owner: PhantomData<Rc<()>>,
}

impl<F: Fn() + Send + Sync + 'static> Timer<F> {
    /// Disarm, join and release the callback. May block until running work
    /// finishes. Idempotent on success.
    pub fn cancel(&mut self) -> io::Result<()> {
        self.inner.cancel()
    }
}

/// Start a one-shot timer after a positive delay. The timer retains the callback
/// until cancelled or dropped, even after the notification.
pub fn after<F: Fn() + Send + Sync + 'static>(
    delay: Duration,
    callback: F,
) -> io::Result<Timer<F>> {
    start(delay, false, callback)
}

/// Start a periodic timer. The first notification follows one period.
pub fn periodic<F: Fn() + Send + Sync + 'static>(
    period: Duration,
    callback: F,
) -> io::Result<Timer<F>> {
    start(period, true, callback)
}

fn start<F: Fn() + Send + Sync + 'static>(
    delay: Duration,
    repeat: bool,
    callback: F,
) -> io::Result<Timer<F>> {
    // Round up to whole milliseconds. This bounds the native interval
    // representation; the actual resolution is determined by the provider.
    let milliseconds = i32::try_from(delay.as_nanos().div_ceil(1_000_000))
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    if milliseconds == 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(Timer {
        inner: platform::Timer::start(milliseconds, repeat, callback)?,
        owner: PhantomData,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_period_is_rejected() {
        for duration in [Duration::ZERO, Duration::MAX] {
            assert!(matches!(periodic(duration, || {}), Err(error)
                if error.kind() == io::ErrorKind::InvalidInput));
        }
    }
}
