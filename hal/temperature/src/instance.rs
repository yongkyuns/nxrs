use crate::{
    operation::{Operation, Time},
    Device, DeviceError, Progress, Retirement, Sealed, Session,
};
use peripheral::temperature::Temperature;
use std::{
    sync::atomic::{AtomicU8, Ordering},
    time::Instant,
};

const FREE: u8 = 0;
const ACTIVE: u8 = 1;
const QUARANTINED: u8 = 2;

struct Lease(&'static AtomicU8);
impl Lease {
    fn acquire(state: &'static AtomicU8) -> Result<Self, DeviceError> {
        state
            .compare_exchange(FREE, ACTIVE, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|old| {
                if old == QUARANTINED {
                    DeviceError::Io
                } else {
                    DeviceError::Busy
                }
            })?;
        Ok(Self(state))
    }
    fn quarantine(&self) {
        self.0.store(QUARANTINED, Ordering::Release);
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let _ = self
            .0
            .compare_exchange(ACTIVE, FREE, Ordering::Release, Ordering::Relaxed);
    }
}

/// Canonical catalogue instance: one physical sensor, one owner at a time.
pub struct Instance<S, B> {
    binding: B,
    open_sensor: fn(B) -> Result<S, DeviceError>,
    state: AtomicU8,
}
impl<S, B> Instance<S, B> {
    /// Construct the canonical temperature device for the validated catalogue binding.
    pub const fn new(binding: B, open_sensor: fn(B) -> Result<S, DeviceError>) -> Self {
        Self {
            binding,
            open_sensor,
            state: AtomicU8::new(FREE),
        }
    }
}
impl<S, B> Sealed for Instance<S, B> {}
impl<S: Temperature + Send + 'static, B: Copy + Sync + 'static> Device for Instance<S, B> {
    fn open(&'static self) -> Result<impl Session + Send + 'static, DeviceError> {
        let lease = Lease::acquire(&self.state)?;
        let sensor = (self.open_sensor)(self.binding)?;
        Ok(Running {
            operation: Some(Operation::new(sensor)),
            lease: Some(lease),
        })
    }
}

struct Running<S: Temperature> {
    operation: Option<Operation<S>>,
    lease: Option<Lease>,
}
impl<S: Temperature> Running<S> {
    fn release(&mut self, uncertain: bool) {
        if uncertain {
            if let Some(lease) = &self.lease {
                lease.quarantine();
            }
        }
        self.operation = None;
        self.lease = None;
    }
}
impl<S: Temperature> Session for Running<S> {
    fn sample(&mut self) -> Result<Progress, DeviceError> {
        self.operation
            .as_mut()
            .ok_or(DeviceError::Closed)?
            .sample(Time::now)
    }
    fn close(&mut self) -> Result<Retirement, DeviceError> {
        let Some(operation) = self.operation.as_mut() else {
            return Ok(Retirement::Closed);
        };
        let result = operation.close(Instant::now());
        if !matches!(result, Ok(Retirement::Pending(_))) {
            self.release(result.is_err());
        }
        result
    }
}
impl<S: Temperature> Drop for Running<S> {
    fn drop(&mut self) {
        if let Some(operation) = self.operation.as_mut() {
            let uncertain = operation.abandon().is_err();
            self.release(uncertain);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use peripheral::temperature::Error;

    struct Faulty;
    impl Temperature for Faulty {
        const CONVERSION_TIMEOUT_US: u32 = 30_000;
        fn initialize(&mut self) -> Result<(), Error> {
            Ok(())
        }
        fn start(&mut self) -> Result<(), Error> {
            Err(Error::Io)
        }
        fn try_read(&mut self) -> Result<Option<f32>, Error> {
            unreachable!()
        }
        fn stop(&mut self) -> Result<(), Error> {
            Err(Error::Busy)
        }
    }

    #[test]
    fn exclusive_lease_survives_uncertain_abandonment() {
        static DEVICE: Instance<Faulty, ()> = Instance::new((), |_| Ok(Faulty));
        let mut unopened = DEVICE.open().unwrap();
        assert_eq!(DEVICE.open().err(), Some(DeviceError::Busy));
        assert_eq!(unopened.close(), Ok(Retirement::Closed));
        let mut active = DEVICE.open().unwrap();
        assert_eq!(active.sample(), Err(DeviceError::Io));
        drop(active);
        assert_eq!(DEVICE.open().err(), Some(DeviceError::Io));
    }
}
