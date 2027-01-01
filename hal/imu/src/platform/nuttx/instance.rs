//! Canonical storage remains in the device; a worker borrows it until retirement.
use super::device_state::DeviceState;
use super::{device, events};
use crate::session;
use crate::{AppliedConfig, Config, Device, DeviceError, Event, Session, api::Sealed};
use acquisition::{probe::Trace, readiness};
use peripheral::imu::{Error, Imu};
use std::sync::Mutex;

/// Permanent storage for catalogue wiring. Declare each physical endpoint
/// once, after profile validation; aliases must share that same static instance.
/// Applications acquire devices through their catalogue, never construct them.
pub struct Instance<S: Imu + Send + 'static, R: 'static> {
    id: &'static str,
    irq_path: Option<&'static str>,
    state: DeviceState,
    storage: Mutex<Option<device::Device<S>>>,
    open_resources: fn(Trace) -> Result<R, DeviceError>,
    initialize: fn(R, S::Settings) -> Result<S, Error>,
}
impl<S: Imu + Send + 'static, R: 'static> Instance<S, R> {
    /// Construct one owner for a validated catalogue declaration or HAL test.
    /// `cargo nxrs build` checks construction-module use in production consumers.
    /// This remains a public, safe factory; it does not reserve an endpoint
    /// against another handwritten factory or a native caller.
    pub const fn new(
        id: &'static str,
        irq_path: Option<&'static str>,
        open_resources: fn(Trace) -> Result<R, DeviceError>,
        initialize: fn(R, S::Settings) -> Result<S, Error>,
    ) -> Self {
        Self {
            id,
            irq_path,
            state: DeviceState::new(),
            storage: Mutex::new(None),
            open_resources,
            initialize,
        }
    }

    /// Acquire the physical IMU and initialize the configured driver and trace before starting capture.
    pub fn start(
        &'static self,
        config: Config,
        trace: Trace,
        prepare: impl FnOnce(&mut S) -> Result<(), Error>,
        sink: impl FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static,
    ) -> Result<(impl Session + Send + 'static, AppliedConfig), DeviceError> {
        self.start_observed(config, trace, prepare, sink, |_, _, _| true)
    }

    fn start_observed<P: Send + 'static>(
        &'static self,
        config: Config,
        trace: Trace,
        prepare: impl FnOnce(&mut S) -> Result<P, Error>,
        sink: impl FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static,
        mut observe: impl FnMut(&mut S, &mut dyn FnMut(Event) -> bool, &mut P) -> bool + Send + 'static,
    ) -> Result<(impl Session + Send + 'static, AppliedConfig), DeviceError> {
        let observed = trace.clone();
        let device = device::Device::open(
            config,
            self.irq_path,
            trace,
            &self.state,
            || (self.open_resources)(observed),
            self.initialize,
        )?;
        let (device, mut prepared) = device.prepare(prepare)?;
        let applied = device.applied_config();
        {
            let mut storage = self.storage.lock().map_err(|_| {
                self.state.mark_faulted();
                DeviceError::Io
            })?;
            debug_assert!(storage.is_none());
            *storage = Some(device);
        }
        // Destroy the sink before device cleanup, even if cancellation setup fails.
        let delivery = (sink, Retained(self));
        let cancel = readiness::Cancel::new(events::pipe).map_err(|_| DeviceError::Io)?;
        let wake = cancel.reader.clone();
        session::start(
            session::ACQUISITION_STACK_BYTES,
            cancel,
            delivery,
            move |stop, emit| {
                let mut storage = self.storage.lock().map_err(|_| DeviceError::Io)?;
                storage
                    .as_mut()
                    .ok_or(DeviceError::Io)?
                    .run(stop, &wake, emit, |sensor, emit| {
                        observe(sensor, emit, &mut prepared)
                    })
            },
        )
        .map(|session| (session, applied))
        .map_err(|_| DeviceError::Io)
    }
}

// Dropped after the sink and terminal delivery, including spawn failure/panic.
// Cleanup and descriptor destruction finish before the device becomes available.
struct Retained<S: Imu + Send + 'static, R: 'static>(&'static Instance<S, R>);
impl<S: Imu + Send + 'static, R: 'static> Drop for Retained<S, R> {
    fn drop(&mut self) {
        let mut storage = self.0.storage.lock().unwrap_or_else(|error| {
            self.0.state.mark_faulted();
            error.into_inner()
        });
        drop(storage.take());
    }
}
impl<S: Imu + Send + 'static, R: 'static> Sealed for Instance<S, R> {}
impl<S: Imu + Send + 'static, R: 'static> Device for Instance<S, R> {
    fn id(&self) -> &'static str {
        self.id
    }
    fn default_config(&self) -> Result<Config, DeviceError> {
        Ok(S::DEFAULT)
    }
    fn resolve(&self, config: Config) -> Result<AppliedConfig, DeviceError> {
        device::resolve::<S>(config).map(|(_, applied)| applied)
    }
    fn supports_temperature(&self) -> bool {
        S::TEMPERATURE_SUPPORTED
    }

    fn open<T: FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static>(
        &'static self,
        config: Config,
        sink: T,
    ) -> Result<(impl Session + Send + 'static, AppliedConfig), DeviceError> {
        self.start(config, Trace::for_source("imu", self.id), |_| Ok(()), sink)
    }

    fn open_with_temperature<
        T: FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static,
    >(
        &'static self,
        config: Config,
        sink: T,
    ) -> Result<(impl Session + Send + 'static, AppliedConfig), DeviceError> {
        self.start_observed(
            config,
            Trace::for_source("imu", self.id),
            |sensor| match sensor.enable_temperature() {
                Ok(()) => Ok(Some(crate::temperature::Sampler::default())),
                Err(Error::Unsupported) => Ok(None),
                Err(error) => Err(error),
            },
            sink,
            |sensor, emit, sampler| {
                sampler
                    .as_mut()
                    .and_then(|sampler| sampler.read(sensor))
                    .is_none_or(|reading| emit(Event::Temperature(reading)))
            },
        )
    }
}
