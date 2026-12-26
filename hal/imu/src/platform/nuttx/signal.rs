//! Platform-local wake sources; both feed the same FIFO acquisition loop.
use super::{
    device::{gpio_error, Irq},
    events,
};
use crate::DeviceError;
use acquisition::readiness::timeout_ms;
use std::{
    fs::File,
    io::ErrorKind,
    os::fd::AsRawFd,
    time::{Duration, Instant},
};

pub(super) enum Signal {
    Interrupt {
        irq: Irq,
        ready: Option<bool>,
    },
    Periodic {
        period: Duration,
        next_deadline: Instant,
    },
}

pub(super) struct Wake {
    pub(super) periodic_deadline: Option<Instant>,
}

impl Signal {
    pub(super) fn new(irq: Option<Irq>, period: Duration) -> Self {
        match irq {
            Some(irq) => Self::Interrupt { irq, ready: None },
            None => {
                assert!(!period.is_zero());
                Self::Periodic {
                    period,
                    next_deadline: Instant::now() + period,
                }
            }
        }
    }
    pub(super) fn wait(
        &mut self,
        cancel: &File,
        progress_deadline: Instant,
    ) -> Result<Option<Wake>, DeviceError> {
        match self {
            Self::Interrupt { irq, ready } => {
                // Close the sensor-enable/initial-wait race without losing a level.
                if ready.is_none() {
                    *ready = Some(irq.read().map_err(gpio_error)?);
                }
                if !ready.unwrap_or(false) {
                    loop {
                        let timeout = timeout_ms(progress_deadline);
                        match events::poll(
                            irq.file().as_raw_fd(),
                            Some(cancel.as_raw_fd()),
                            timeout,
                        ) {
                            Ok(events::Readiness::Cancelled) => return Ok(None),
                            Ok(events::Readiness::Device) => break,
                            Ok(events::Readiness::Timeout) => {}
                            Err(error) if error.kind() == ErrorKind::Interrupted => {}
                            Err(_) => return Err(DeviceError::Io),
                        }
                        // A notification may have arrived while the task was
                        // waking from the timed wait. Check pending readiness once
                        // with a zero timeout before declaring the missing IRQ.
                        if timeout == 0 {
                            return Err(DeviceError::InterruptTimeout);
                        }
                    }
                }
                irq.read().map_err(gpio_error)?; // acknowledge the GPIO notification before FIFO I/O
                Ok(Some(Wake {
                    periodic_deadline: None,
                }))
            }
            Self::Periodic {
                period,
                next_deadline,
            } => {
                let Some(now) = wait_until(cancel, (*next_deadline).min(progress_deadline))? else {
                    return Ok(None);
                };
                // If the progress deadline falls between scheduled drains,
                // make one final read before deciding that the FIFO is empty.
                Ok(Some(Wake {
                    periodic_deadline: advance_periodic_deadline(next_deadline, *period, now),
                }))
            }
        }
    }

    pub(super) fn retry(
        &mut self,
        cancel: &File,
        interval: Duration,
        progress_deadline: Instant,
    ) -> Result<bool, DeviceError> {
        let Self::Interrupt { ready, .. } = self else {
            // Periodic acquisition already waits for the next scheduled drain.
            return Ok(true);
        };
        // The FIFO may keep the watermark asserted after the edge was acknowledged.
        // Retry at the normal delivery cadence even if another edge never arrives.
        let deadline = (Instant::now() + interval).min(progress_deadline);
        if wait_until(cancel, deadline)?.is_none() {
            return Ok(false);
        }
        *ready = Some(true);
        Ok(true)
    }

    pub(super) fn drained(&mut self) -> Result<bool, DeviceError> {
        if let Self::Interrupt { irq, ready } = self {
            let high = irq.read().map_err(gpio_error)?;
            *ready = Some(high);
            return Ok(high);
        }
        Ok(false)
    }

    pub(super) fn close(&mut self) -> Result<(), DeviceError> {
        match self {
            Self::Interrupt { irq, .. } => irq.unregister().map_err(gpio_error),
            Self::Periodic { .. } => Ok(()),
        }
    }
}

/// Ignore early wakes and interruptions while retaining the absolute deadline.
fn wait_until(cancel: &File, deadline: Instant) -> Result<Option<Instant>, DeviceError> {
    loop {
        match events::tick(cancel.as_raw_fd(), timeout_ms(deadline)) {
            Ok(false) => return Ok(None),
            Ok(true) => {}
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return Err(DeviceError::Io),
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(Some(now));
        }
    }
}

/// Keep early wakes on schedule and skip missed periods instead of accumulating reads.
pub(super) fn advance_periodic_deadline(
    next_deadline: &mut Instant,
    period: Duration,
    now: Instant,
) -> Option<Instant> {
    if now < *next_deadline {
        return None;
    }
    let due = *next_deadline;
    *next_deadline += period;
    if *next_deadline <= now {
        *next_deadline = now + period;
    }
    Some(due)
}
