//! One device owner, one cancellable acquisition task, two explicit wake modes.
use crate::{
    api::Sealed,
    capture::{Capture, Wake},
    AppliedConfig, Device, DeviceError, Event, Fault, JoinError, Session,
};
use acquisition::{
    nuttx as events,
    readiness::{timeout_ms, Cancel},
    Worker,
};
use peripheral::ppg::Ppg;
use std::{
    fs::File,
    io::ErrorKind,
    os::fd::AsRawFd,
    sync::atomic::{AtomicBool, AtomicU8, Ordering},
    time::{Duration, Instant},
};

const STACK_BYTES: usize = 16 * 1024;
const RETIRE_TIMEOUT: Duration = Duration::from_millis(500);
const FREE: u8 = 0;
const ACTIVE: u8 = 1;
const QUARANTINED: u8 = 2;

struct Lease(&'static AtomicU8);

impl Lease {
    fn acquire(state: &'static AtomicU8) -> Result<Self, DeviceError> {
        state
            .compare_exchange(FREE, ACTIVE, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|previous| {
                if previous == QUARANTINED {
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

type Irq = gpio::Interrupt<&'static AtomicU8>;

fn gpio_error(_: gpio::Error) -> DeviceError {
    // The profile admits this interrupt explicitly. Missing native support
    // is a configured resource failure, never an absent optional sensor.
    DeviceError::Io
}

struct Opened<S: Ppg> {
    sensor: S,
    irq: Option<Irq>,
    lease: Lease,
    closed: bool,
}

impl<S: Ppg> Opened<S> {
    fn close(&mut self) -> Result<(), DeviceError> {
        if core::mem::replace(&mut self.closed, true) {
            return Ok(());
        }
        let sensor = self.sensor.stop().map_err(DeviceError::from);
        let irq = self
            .irq
            .as_mut()
            .map_or(Ok(()), |irq| irq.unregister().map_err(gpio_error));
        let result = sensor.and(irq);
        if result.is_err() {
            self.lease.quarantine();
        }
        result
    }
}

impl<S: Ppg> Drop for Opened<S> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

/// One permanent instance of a configured physical device. The catalogue
/// supplies concrete chip settings and opens its selected SPI resource.
pub struct Instance<S: Ppg, B> {
    id: &'static str,
    irq_path: Option<&'static str>,
    binding: B,
    settings: S::Settings,
    open_sensor: fn(B) -> Result<S, DeviceError>,
    state: AtomicU8,
}

impl<S: Ppg, B> Instance<S, B> {
    /// Define the canonical optical device for catalogue wiring, using validated resources and settings.
    pub const fn new(
        id: &'static str,
        irq_path: Option<&'static str>,
        binding: B,
        settings: S::Settings,
        open_sensor: fn(B) -> Result<S, DeviceError>,
    ) -> Self {
        Self {
            id,
            irq_path,
            binding,
            settings,
            open_sensor,
            state: AtomicU8::new(FREE),
        }
    }
}

impl<S: Ppg, B> Sealed for Instance<S, B> {}

impl<S, B> Device for Instance<S, B>
where
    S: Ppg + Send + 'static,
    S::Settings: Sync,
    B: Copy + Sync + 'static,
{
    fn id(&self) -> &'static str {
        self.id
    }

    fn open(
        &'static self,
        mut sink: impl FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static,
    ) -> Result<(impl Session + Send + 'static, AppliedConfig), DeviceError> {
        let lease = Lease::acquire(&self.state)?;
        let cancel = Cancel::new(events::pipe).map_err(|_| DeviceError::Io)?;
        let reader = cancel.reader.clone();
        let mut device = Opened {
            sensor: (self.open_sensor)(self.binding)?,
            irq: None,
            lease,
            closed: false,
        };
        device.sensor.reset()?;
        let deadline = Instant::now() + Duration::from_micros(u64::from(S::RESET_DELAY_US));
        if !wait_until(&reader, deadline)? {
            return Err(DeviceError::Io);
        }
        let config = device.sensor.configure(self.settings)?;
        let mut capture = Capture::new(config)?;
        if let Some(path) = self.irq_path {
            let irq = gpio::Interrupt::open_with_context(
                path,
                gpio::Edge::Falling,
                &self.state,
                |state| state.store(QUARANTINED, Ordering::Release),
            )
            .map_err(gpio_error)?;
            // The configured chip is in shutdown. Admit only an inactive
            // line and a timestamp-capable endpoint before conversion starts.
            if !irq.read().map_err(gpio_error)? {
                return Err(DeviceError::SignalFault);
            }
            let _ = irq.take_timestamp().map_err(gpio_error)?;
            device.irq = Some(irq);
        }
        let started_us = acquisition::monotonic_us();
        device.sensor.start()?;
        let worker = Worker::start("ppg", STACK_BYTES, cancel, (), move |stop, _| {
            let capture_error = run(
                &mut device,
                &mut capture,
                config,
                started_us,
                &reader,
                stop,
                &mut sink,
            )
            .err();
            let retirement = device.close().err();
            let fault = Fault {
                next_sequence: Some(capture.next_sequence()),
                capture: capture_error,
                retirement,
            };
            let result = if capture_error.is_some() || retirement.is_some() {
                if !matches!(capture_error, Some(DeviceError::Delivery(_))) {
                    let _ = sink(Event::Failed(fault));
                }
                Err(fault)
            } else {
                Ok(())
            };
            // Retain the physical lease until the callback and device are
            // both retired, even when delivery or cleanup failed.
            drop(sink);
            drop(device);
            result
        })
        .map_err(|_| DeviceError::Io)?;
        Ok((Running(worker), config))
    }
}

struct Running(Worker<Cancel, Fault>);

impl Session for Running {
    fn request_stop(&mut self) -> Result<(), DeviceError> {
        self.0.request_stop().map_err(|_| DeviceError::Io)
    }

    fn is_finished(&self) -> bool {
        self.0.is_finished()
    }

    fn join(&mut self) -> Result<(), JoinError> {
        if !self.is_finished() && self.request_stop().is_err() && !self.is_finished() {
            return Err(JoinError::Pending);
        }
        self.0
            .join_until(
                Instant::now() + RETIRE_TIMEOUT,
                Fault {
                    next_sequence: None,
                    capture: Some(DeviceError::Io),
                    retirement: None,
                },
            )
            .ok_or(JoinError::Pending)?
            .map_err(JoinError::Fault)
    }
}

fn wait_until(cancel: &File, deadline: Instant) -> Result<bool, DeviceError> {
    loop {
        match events::tick(cancel.as_raw_fd(), timeout_ms(deadline)) {
            Ok(false) => return Ok(false),
            Ok(true) if Instant::now() >= deadline => return Ok(true),
            Ok(true) => {}
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return Err(DeviceError::Io),
        }
    }
}

fn irq_wait(
    irq: &Irq,
    cancel: &File,
    deadline: Instant,
    started_us: u64,
    last: &mut Option<usize>,
) -> Result<Option<Wake>, DeviceError> {
    loop {
        // Peek before polling to avoid losing an edge during sensor start.
        if let Some((sequence, edge_us)) = irq.take_timestamp().map_err(gpio_error)? {
            if edge_us < started_us || last.is_some_and(|old| sequence != old.wrapping_add(1)) {
                return Err(DeviceError::Gap);
            }
            *last = Some(sequence);
            return Ok(Some(Wake::Interrupt { edge_us }));
        }
        let timeout = timeout_ms(deadline);
        match events::poll(irq.file().as_raw_fd(), Some(cancel.as_raw_fd()), timeout) {
            Ok(events::Readiness::Cancelled) => return Ok(None),
            Ok(events::Readiness::Device) => {
                // A notified endpoint must retain a timestamp. Repeating a
                // readiness-only poll behind a stuck level would spin.
                let Some((sequence, edge_us)) = irq.take_timestamp().map_err(gpio_error)? else {
                    return Err(DeviceError::Timing);
                };
                if edge_us < started_us || last.is_some_and(|old| sequence != old.wrapping_add(1)) {
                    return Err(DeviceError::Gap);
                }
                *last = Some(sequence);
                return Ok(Some(Wake::Interrupt { edge_us }));
            }
            Ok(events::Readiness::Timeout) if timeout == 0 => return Err(DeviceError::Timeout),
            Ok(events::Readiness::Timeout) => {}
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return Err(DeviceError::Io),
        }
    }
}

fn run<S: Ppg>(
    device: &mut Opened<S>,
    capture: &mut Capture,
    config: AppliedConfig,
    started_us: u64,
    cancel: &File,
    stop: &AtomicBool,
    sink: &mut impl FnMut(Event) -> messaging::DeliveryResult<Event>,
) -> Result<(), DeviceError> {
    let period = Duration::from_micros(u64::from(config.delivery_interval_us));
    let progress = 3 * period;
    let mut deadline = Instant::now() + progress;
    let mut periodic = Instant::now() + period;
    let mut last_edge = None;
    while !stop.load(Ordering::Acquire) {
        let wake = if let Some(irq) = &device.irq {
            let Some(wake) = irq_wait(irq, cancel, deadline, started_us, &mut last_edge)? else {
                break;
            };
            wake
        } else {
            if !wait_until(cancel, periodic.min(deadline))? {
                break;
            }
            let now = Instant::now();
            if now >= periodic {
                let skipped =
                    now.saturating_duration_since(periodic).as_micros() / period.as_micros() + 1;
                periodic += period * u32::try_from(skipped).map_err(|_| DeviceError::Timing)?;
            }
            Wake::Periodic
        };
        if capture.drain(
            &mut device.sensor,
            wake,
            stop,
            acquisition::monotonic_us,
            sink,
        )? != 0
        {
            deadline = Instant::now() + progress;
        } else if Instant::now() >= deadline && !stop.load(Ordering::Acquire) {
            return Err(DeviceError::Timeout);
        }
    }
    Ok(())
}

/// Native optical device construction reserved for catalogue wiring and qualification.
pub mod construction {
    pub use super::Instance;
}
