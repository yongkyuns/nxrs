//! Native capture and control admission. Only stop may run in a frame ISR.
use core::sync::atomic::{AtomicU32, Ordering};

const CLOSED: u32 = 0;
const IDLE: u32 = 1;
const CONFIGURING: u32 = 2;
const CAPTURING: u32 = 3;
const CLOSING: u32 = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Admission {
    Closed,
    Busy,
}

pub(crate) struct Session(AtomicU32);

impl Session {
    pub(crate) const fn new() -> Self {
        Self(AtomicU32::new(CLOSED))
    }

    fn acquire(&self, expected: u32, next: u32) -> Result<(), Admission> {
        self.0
            .compare_exchange(expected, next, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ())
            .map_err(|state| {
                if state == CLOSED {
                    Admission::Closed
                } else {
                    Admission::Busy
                }
            })
    }

    pub(crate) fn init(&self) -> Result<(), Admission> {
        self.acquire(CLOSED, CONFIGURING)
    }

    pub(crate) fn control(&self) -> Result<(), Admission> {
        self.acquire(IDLE, CONFIGURING)
    }

    pub(crate) fn finish(&self, ready: bool) {
        let next = if ready { IDLE } else { CLOSED };
        if let Err(CLOSING) =
            self.0
                .compare_exchange(CONFIGURING, next, Ordering::AcqRel, Ordering::Acquire)
        {
            // A concurrent last close may retire the sensor while a task is
            // configuring it. Preserve closing until that task has left I2C.
            self.0.store(CLOSED, Ordering::Release);
        }
    }

    pub(crate) fn start(&self) -> Result<(), Admission> {
        self.acquire(IDLE, CAPTURING)
    }

    pub(crate) fn stop(&self) {
        // Failed native start can also be rolled back by stop. Never release
        // a control operation that has not left the bus.
        let _ = self
            .0
            .compare_exchange(CAPTURING, IDLE, Ordering::AcqRel, Ordering::Acquire);
    }

    pub(crate) fn close(&self) {
        let previous = self.0.swap(CLOSING, Ordering::AcqRel);
        if previous != CONFIGURING && previous != CLOSING {
            self.0.store(CLOSED, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_and_bus_configuration_exclude_each_other() {
        let session = Session::new();
        assert_eq!(session.start(), Err(Admission::Closed));
        session.init().unwrap();
        session.finish(true);
        session.control().unwrap();
        assert_eq!(session.start(), Err(Admission::Busy));
        assert_eq!(session.control(), Err(Admission::Busy));
        session.stop(); // Native start rollback cannot release the control.
        assert_eq!(session.start(), Err(Admission::Busy));
        session.finish(true);
        session.start().unwrap();
        assert_eq!(session.control(), Err(Admission::Busy));
        session.stop();
        session.control().unwrap();
        session.close();
        assert_eq!(session.init(), Err(Admission::Busy));
        session.finish(true);
        session.init().unwrap();
        session.finish(false);
        assert_eq!(session.start(), Err(Admission::Closed));
    }
}
