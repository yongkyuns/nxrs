//! Consumer-owned timers for task-context event delivery.
use std::time::{Duration, Instant};

/// Invalid timer configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerError {
    ZeroPeriod,
    DeadlineOverflow,
}

/// A timer that produces a typed event when selected by an inbox.
///
/// The caller owns the timer. It uses fixed storage, with no worker, queue slot
/// or additional allocation. The event constructor runs in consumer task
/// context after the inbox releases its lock.
pub struct Timer<E> {
    deadline: Option<Instant>,
    period: Option<Duration>,
    event: fn() -> E,
}

impl<E> Timer<E> {
    /// Deliver one event after the delay. A zero delay is immediately ready.
    pub fn after(delay: Duration, event: fn() -> E) -> Result<Self, TimerError> {
        Self::start(delay, None, event)
    }

    /// Deliver an event each period, starting one period from now. Late
    /// observations coalesce missed periods and resume without a catch-up burst.
    /// If an entire period was missed, the next period starts at receipt.
    /// A future unrepresentable deadline disarms the timer.
    pub fn periodic(period: Duration, event: fn() -> E) -> Result<Self, TimerError> {
        if period.is_zero() {
            return Err(TimerError::ZeroPeriod);
        }
        Self::start(period, Some(period), event)
    }

    fn start(
        delay: Duration,
        period: Option<Duration>,
        event: fn() -> E,
    ) -> Result<Self, TimerError> {
        let deadline = Instant::now()
            .checked_add(delay)
            .ok_or(TimerError::DeadlineOverflow)?;
        Ok(Self {
            deadline: Some(deadline),
            period,
            event,
        })
    }

    /// Disable future expirations. Replacing the timer starts a new schedule.
    pub fn cancel(&mut self) {
        self.deadline = None;
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub(crate) fn expire(&mut self, deadline: Instant, now: Instant) -> E {
        self.deadline = self.period.and_then(|period| {
            let next = deadline.checked_add(period)?;
            if next > now {
                Some(next)
            } else {
                now.checked_add(period)
            }
        });
        (self.event)()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periodic_timer_coalesces_overdue_ticks() {
        let period = Duration::from_millis(10);
        let mut timer = Timer::periodic(period, || 7).unwrap();
        let deadline = timer.deadline().unwrap();
        assert_eq!(timer.expire(deadline, deadline + period / 2), 7);
        assert_eq!(timer.deadline(), Some(deadline + period));

        let next = timer.deadline().unwrap();
        let late = next + period * 3;
        assert_eq!(timer.expire(next, late), 7);
        assert_eq!(timer.deadline(), Some(late + period));
        timer.cancel();
        assert_eq!(timer.deadline(), None);
    }

    #[test]
    fn invalid_period_and_unrepresentable_deadline_are_rejected() {
        assert!(matches!(
            Timer::periodic(Duration::ZERO, || ()),
            Err(TimerError::ZeroPeriod)
        ));
        assert!(matches!(
            Timer::after(Duration::MAX, || ()),
            Err(TimerError::DeadlineOverflow)
        ));
    }
}
