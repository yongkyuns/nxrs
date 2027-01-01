//! NuttX UART resource ownership. Receiver protocol stays in ordinary Rust.
#[cfg(feature = "playback")]
pub use crate::playback::construction as playback;
use crate::session;
#[cfg(test)]
use crate::test_support::{events, ffi};
use crate::{receiver::Receiver, DeviceError, Event, Session};
#[cfg(not(test))]
use acquisition::nuttx as events;
use acquisition::{readiness::timeout_ms, Wake};
use core::sync::atomic::{AtomicU8, Ordering};
use peripheral::gnss::Receiver as Protocol;
use pps_line::PpsLine;
use std::sync::{Arc, Mutex};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    time::{Duration, Instant},
};
#[cfg(not(test))]
#[allow(unsafe_code)]
mod ffi;
mod pps_line;

const TRANSACTION_BUDGET: Duration = Duration::from_secs(1);
const BAUD_PROBE_BUDGET: Duration = Duration::from_millis(200);

struct CommandPipe {
    reader: File,
    writer: File,
}
impl Wake for CommandPipe {
    fn wake(&self) -> io::Result<()> {
        loop {
            match (&self.writer).write(&[1]) {
                Ok(1) => return Ok(()),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(error) => return Err(error),
                _ => return Err(io::Error::from(io::ErrorKind::WriteZero)),
            }
        }
    }
}
impl CommandPipe {
    fn drain(&self) -> io::Result<()> {
        let mut bytes = [0; 32];
        loop {
            match (&self.reader).read(&mut bytes) {
                Ok(0) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof)),
                Ok(_) => return Ok(()),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(error) => return Err(error),
            }
        }
    }
}
struct CommandWake(Arc<CommandPipe>);
impl Wake for CommandWake {
    fn wake(&self) -> io::Result<()> {
        self.0.wake()
    }
}
struct ControlledSession {
    worker: session::SessionWorker<CommandWake>,
    aiding: Option<crate::AidingHandle>,
    control: Option<crate::aiding::Stop>,
}
impl Session for ControlledSession {
    fn aiding(&mut self) -> Option<crate::AidingHandle> {
        self.aiding.take()
    }
    fn request_stop(&mut self) -> Result<(), DeviceError> {
        if let Some(control) = &self.control {
            control.request();
        }
        Session::request_stop(&mut self.worker)
    }
    fn join(&mut self) -> Result<(), DeviceError> {
        if let Some(control) = &self.control {
            control.request();
        }
        Session::join(&mut self.worker)
    }
    fn is_finished(&self) -> bool {
        self.worker.is_finished()
    }
    fn dropped(&self) -> u32 {
        self.worker.dropped()
    }
}
impl Drop for ControlledSession {
    fn drop(&mut self) {
        if let Some(control) = &self.control {
            control.request();
        }
    }
}

struct UseGuard(&'static AtomicU8);
impl Drop for UseGuard {
    fn drop(&mut self) {
        let _ = self
            .0
            .compare_exchange(1, 0, Ordering::AcqRel, Ordering::Acquire);
    }
}
struct Port {
    file: File,
    saved: [u8; 64],
    restored: bool,
    state: &'static AtomicU8,
}
impl Port {
    fn restore(&mut self) -> Result<(), DeviceError> {
        if self.restored {
            return Ok(());
        }
        self.restored = true;
        ffi::restore(self.file.as_raw_fd(), &self.saved).map_err(|_| {
            self.state.store(2, Ordering::Release);
            DeviceError::Io
        })
    }
}
impl Drop for Port {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}
/// Owned UART stream supplied to a protocol driver by catalogue construction.
pub struct Serial {
    port: Port,
    _guard: UseGuard,
    transaction_deadline: Option<Instant>,
}
impl Serial {
    // Only setup and rollback block on the descriptor. Streaming and aiding
    // use the worker's ordinary readiness wait and nonblocking I/O. The one
    // active receiver owns all I/O, including each readiness-to-read interval.
    fn transaction<R: Protocol + AsMut<Self>, T>(
        source: &mut R,
        operation: impl FnOnce(&mut R, Instant) -> Result<T, peripheral::gnss::Error>,
    ) -> Result<T, peripheral::gnss::Error> {
        Self::transaction_for(source, TRANSACTION_BUDGET, operation)
    }

    fn transaction_for<R: Protocol + AsMut<Self>, T>(
        source: &mut R,
        budget: Duration,
        operation: impl FnOnce(&mut R, Instant) -> Result<T, peripheral::gnss::Error>,
    ) -> Result<T, peripheral::gnss::Error> {
        let deadline = Instant::now() + budget;
        source.as_mut().transaction_deadline = Some(deadline);
        let result = operation(source, deadline);
        source.as_mut().transaction_deadline = None;
        result
    }

    fn set_baud(&mut self, baud: u32) -> Result<(), peripheral::gnss::Error> {
        let fd = self.port.file.as_raw_fd();
        ffi::configure(fd, &self.port.saved, baud)
            .and_then(|_| ffi::flush_input(fd))
            .map_err(|_| peripheral::gnss::Error::Io)
    }
}

// Receiver link speed is product configuration, retained in receiver RAM
// across joined sessions. Cold boots and a reset during a change can be
// recovered by probing the requested and factory speeds.
fn establish_baud<R: Protocol + AsMut<Serial>>(
    source: &mut R,
    baud: u32,
) -> Result<(), peripheral::gnss::Error> {
    use peripheral::gnss::Error;

    let Some(factory) = source.uart_bootstrap_baud().filter(|rate| *rate != baud) else {
        return Ok(());
    };
    if Serial::transaction_for(source, BAUD_PROBE_BUDGET, Protocol::query_uart_baud) == Ok(baud) {
        return Ok(());
    }
    source.as_mut().set_baud(factory)?;
    if Serial::transaction(source, Protocol::query_uart_baud)? != factory {
        return Err(Error::InvalidData);
    }
    Serial::transaction(source, |source, deadline| {
        source.request_uart_baud(baud, deadline)
    })?;
    // The receiver can change speed before sending its ACK. Finish the old
    // link's transmission, switch the descriptor, and use readback instead.
    ffi::drain(source.as_mut().port.file.as_raw_fd()).map_err(|_| Error::Io)?;
    source.as_mut().set_baud(baud)?;
    // Give the receiver time to apply the RAM configuration before polling it.
    std::thread::sleep(Duration::from_millis(20));
    if Serial::transaction(source, Protocol::query_uart_baud)? != baud {
        return Err(Error::InvalidData);
    }
    Ok(())
}

fn transfer(
    deadline: Option<Instant>,
    mut operation: impl FnMut() -> io::Result<usize>,
    mut poll: impl FnMut(i32) -> io::Result<bool>,
) -> io::Result<usize> {
    let Some(deadline) = deadline else {
        return operation();
    };
    'transfer: loop {
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match operation() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            result => return result,
        }
        loop {
            let timeout = timeout_ms(deadline);
            if timeout == 0 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match poll(timeout) {
                Ok(true) => continue 'transfer,
                Ok(false) => {}
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
}
impl Read for Serial {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        transfer(
            self.transaction_deadline,
            || (&self.port.file).read(bytes),
            |timeout| events::poll_device(self.port.file.as_raw_fd(), false, timeout),
        )
    }
}
impl Write for Serial {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        transfer(
            self.transaction_deadline,
            || (&self.port.file).write(bytes),
            |timeout| events::poll_device(self.port.file.as_raw_fd(), true, timeout),
        )
    }
    fn flush(&mut self) -> io::Result<()> {
        self.port.file.flush()
    }
}
struct Active<R: Protocol + AsRef<Serial> + AsMut<Serial>> {
    receiver: Receiver<R>,
    progress_window: Duration,
    pps: Option<PpsLine>,
    cleaned: bool,
}
impl<R: Protocol + AsRef<Serial> + AsMut<Serial>> Active<R> {
    fn cleanup(&mut self) -> Result<(), DeviceError> {
        if self.cleaned {
            return Ok(());
        }
        self.cleaned = true;
        let pps = self.pps.as_mut().map_or(Ok(()), |line| {
            line.unregister().map_err(|_| DeviceError::Io)
        });
        let receiver = Serial::transaction(&mut self.receiver.source, Protocol::restore)
            .map_err(crate::receiver::map_error);
        let port = self.receiver.source.as_mut().port.restore();
        if receiver.is_err() || port.is_err() {
            self.receiver
                .source
                .as_ref()
                .port
                .state
                .store(2, Ordering::Release);
        }
        pps.and(receiver).and(port)
    }
}
impl<R: Protocol + AsRef<Serial> + AsMut<Serial>> Drop for Active<R> {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}
fn acquire<R: Protocol + AsRef<Serial> + AsMut<Serial>>(
    state: &'static AtomicU8,
    path: &str,
    baud: u32,
    pps_path: Option<&str>,
    construct: fn(Serial) -> R,
) -> Result<Active<R>, DeviceError> {
    state
        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
        .map_err(|value| {
            if value == 1 {
                DeviceError::Busy
            } else {
                DeviceError::Io
            }
        })?;
    let guard = UseGuard(state);
    let mut pps = pps_path
        .map(|path| {
            PpsLine::open_rising_with_context(path, state, |state| {
                state.store(2, Ordering::Release)
            })
            .map_err(|_| DeviceError::Io)
        })
        .transpose()?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(events::nonblocking_flag())
        .open(path)
        .map_err(|_| DeviceError::Io)?;
    let mut saved = [0; 64];
    ffi::capture(file.as_raw_fd(), &mut saved).map_err(|_| DeviceError::Io)?;
    let port = Port {
        file,
        saved,
        restored: false,
        state,
    };
    ffi::configure(port.file.as_raw_fd(), &port.saved, baud).map_err(|_| DeviceError::Io)?;
    let mut source = construct(Serial {
        port,
        _guard: guard,
        transaction_deadline: None,
    });
    establish_baud(&mut source, baud).map_err(crate::receiver::map_error)?;
    let configured = Serial::transaction(&mut source, Protocol::configure).and_then(|interval| {
        // Allow four navigation reports, with a minimum one-second window.
        if interval.is_zero() {
            return Err(peripheral::gnss::Error::InvalidData);
        }
        let window = interval
            .checked_mul(4)
            .ok_or(peripheral::gnss::Error::InvalidData)?
            .max(Duration::from_secs(1));
        if Instant::now().checked_add(window).is_none() {
            return Err(peripheral::gnss::Error::InvalidData);
        }
        if pps.is_some() {
            Serial::transaction(&mut source, Protocol::enable_time_pulse)?;
        }
        Ok(window)
    });
    let progress_window = match configured {
        Ok(window) => window,
        Err(error) => {
            if Serial::transaction(&mut source, Protocol::restore).is_err() {
                state.store(2, Ordering::Release);
            }
            if let Some(line) = &mut pps {
                let _ = line.unregister();
            }
            return Err(crate::receiver::map_error(error));
        }
    };
    Ok(Active {
        receiver: Receiver::new(source),
        progress_window,
        pps,
        cleaned: false,
    })
}

/// One physical receiver. Catalogue aliases must return this same static object.
pub struct Instance<R: Protocol + AsRef<Serial> + AsMut<Serial> + Send + 'static> {
    id: &'static str,
    path: &'static str,
    pps_path: Option<&'static str>,
    baud: u32,
    state: AtomicU8,
    storage: Mutex<Option<Active<R>>>,
    construct: fn(Serial) -> R,
}
impl<R: Protocol + AsRef<Serial> + AsMut<Serial> + Send + 'static> Instance<R> {
    /// Construct one owner for a validated catalogue declaration or HAL test.
    /// `cargo nxrs build` checks construction-module use in production consumers.
    /// This remains a public, safe factory; it does not reserve the UART against
    /// another handwritten factory or a native caller.
    pub const fn new(
        id: &'static str,
        path: &'static str,
        baud: u32,
        construct: fn(Serial) -> R,
    ) -> Self {
        Self {
            id,
            path,
            pps_path: None,
            baud,
            state: AtomicU8::new(0),
            storage: Mutex::new(None),
            construct,
        }
    }
    #[cfg(feature = "pps")]
    /// Configure the validated GPIO endpoint used for receiver time-pulse association.
    pub const fn with_pps(mut self, path: &'static str) -> Self {
        self.pps_path = Some(path);
        self
    }
}
struct Retained<R: Protocol + AsRef<Serial> + AsMut<Serial> + Send + 'static>(&'static Instance<R>);
impl<R: Protocol + AsRef<Serial> + AsMut<Serial> + Send + 'static> Drop for Retained<R> {
    fn drop(&mut self) {
        let mut storage = self.0.storage.lock().unwrap_or_else(|error| {
            self.0.state.store(2, Ordering::Release);
            error.into_inner()
        });
        *storage = None;
    }
}
impl<R: Protocol + AsRef<Serial> + AsMut<Serial> + Send + 'static> crate::api::Sealed
    for Instance<R>
{
}
impl<R: Protocol + AsRef<Serial> + AsMut<Serial> + Send + 'static> crate::Device for Instance<R> {
    fn id(&self) -> &'static str {
        self.id
    }
    fn open<S: FnMut(Event) -> messaging::DeliveryResult<Event> + Send + 'static>(
        &'static self,
        sink: S,
    ) -> Result<impl Session + Send + 'static, DeviceError> {
        let device = acquire(
            &self.state,
            self.path,
            self.baud,
            self.pps_path,
            self.construct,
        )?;
        let capabilities = device.receiver.source.aiding_capabilities();
        *self.storage.lock().map_err(|_| {
            self.state.store(2, Ordering::Release);
            DeviceError::Io
        })? = Some(device);
        // Keep ownership through terminal delivery, sink destruction and cleanup.
        let delivery = (sink, Retained(self));
        let (reader, writer) = events::pipe().map_err(|_| DeviceError::Io)?;
        let wake = Arc::new(CommandPipe { reader, writer });
        let (aiding, mut control) =
            if capabilities.time || capabilities.position || capabilities.artifact.is_some() {
                let (client, owner) = crate::aiding::channel(capabilities, wake.clone());
                (Some(client), Some(owner))
            } else {
                (None, None)
            };
        let stopping = control.as_ref().map(crate::aiding::Owner::stop_handle);
        let cancel = CommandWake(wake.clone());
        let worker = session::start(session::ACQUISITION_STACK_BYTES, cancel, delivery, move |stop, emit| {
            let trace = acquisition::probe::Trace::for_source("gnss", self.id);
            let mut storage = self.storage.lock().map_err(|_| DeviceError::Io)?;
            let device = storage.as_mut().ok_or(DeviceError::Io)?;
            // A new no-fix navigation report still proves receiver progress.
            let progress_window = device.progress_window;
            let mut invalid_since_progress = false;
            let result = (|| {
                let mut progress_deadline = Instant::now()
                    .checked_add(progress_window)
                    .ok_or(DeviceError::InvalidData)?;
                let mut final_read_pending = true;
                while !stop.load(Ordering::Acquire) {
                    let deadline = control.as_ref().and_then(crate::aiding::Owner::deadline)
                        .map_or(progress_deadline, |deadline| deadline.min(progress_deadline));
                    match events::poll_io(
                        device.receiver.source.as_ref().port.file.as_raw_fd(),
                        wake.reader.as_raw_fd(),
                        control.as_ref().is_some_and(crate::aiding::Owner::writable),
                        timeout_ms(deadline),
                    ) {
                        Ok(events::Readiness::Cancelled) => {
                            wake.drain().map_err(|_| DeviceError::Io)?
                        }
                        Ok(events::Readiness::Device | events::Readiness::Timeout) => {}
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                            if Instant::now() < deadline {
                                continue;
                            }
                        }
                        Err(_) => return Err(DeviceError::Io),
                    }
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    let mut connected = true;
                    let mut progressed = false;
                    trace.wake(None);
                    if let Some(line) = &device.pps {
                        if let Some((sequence, time)) =
                            line.take_timestamp().map_err(|_| DeviceError::Io)?
                        {
                            device.receiver.observe_edge(sequence, time);
                        }
                    }
                    let now = acquisition::monotonic_us();
                    let read = trace.scope("read_parse_deliver", || {
                        device.receiver.read_events(now, |event| {
                            if connected {
                                connected = match event {
                                    Ok(event) => {
                                        // Count decoded fix reports independently of UART batches.
                                        // This precedes delivery; it does not assert sink acceptance.
                                        if matches!(&event, Event::Fix(_)) {
                                            trace.instant("fix_received");
                                        }
                                        if matches!(&event, Event::Fix(_) | Event::NoFix) {
                                            progressed = true;
                                            invalid_since_progress = false;
                                        }
                                        emit(event)
                                    }
                                    Err(_) => {
                                        invalid_since_progress = true;
                                        emit(Event::InvalidFrame)
                                    }
                                };
                            }
                        })
                    });
                    trace.drain(read.is_ok() && connected);
                    read?;
                    if !connected {
                        break;
                    }
                    let now = Instant::now();
                    if progressed {
                        progress_deadline = now
                            .checked_add(progress_window)
                            .ok_or(DeviceError::InvalidData)?;
                        final_read_pending = true;
                    } else if now >= progress_deadline {
                        // A frame can straddle the bounded read at a late
                        // wake. Give queued data one more nonblocking read.
                        // Neither noise nor an incomplete frame renews the deadline.
                        if !core::mem::replace(&mut final_read_pending, false) {
                            return Err(if invalid_since_progress {
                                DeviceError::InvalidData
                            } else {
                                DeviceError::ReportTimeout
                            });
                        }
                    }
                    if let Some(control) = &mut control {
                        if control
                            .advance(
                                &mut device.receiver.source,
                                now,
                                acquisition::monotonic_us(),
                            )
                            .map_err(crate::receiver::map_error)?
                            && !emit(Event::AidingReady)
                        {
                            break;
                        }
                    }
                }
                Ok(())
            })();
            let cancelled = device
                .receiver
                .source
                .cancel_aiding()
                .map_err(crate::receiver::map_error);
            if let Some(control) = &mut control {
                let completion = if result.is_err() || cancelled.is_err() {
                    Err(crate::aiding::SubmitError::Io)
                } else {
                    Ok(crate::aiding::Outcome::Cancelled)
                };
                if control.close(completion) {
                    let _ = emit(Event::AidingReady);
                }
            }
            let cleanup = device.cleanup();
            result.and(cancelled).and(cleanup)
        })
        .map_err(|_| DeviceError::Io)?;
        Ok(ControlledSession {
            worker,
            aiding,
            control: stopping,
        })
    }
}

#[cfg(test)]
mod transaction_tests {
    use super::*;
    use io::ErrorKind::{Interrupted, TimedOut, WouldBlock};

    #[test]
    fn transaction_retries_io_after_readiness() {
        let mut calls = [
            Err(Interrupted.into()),
            Err(WouldBlock.into()),
            Err(WouldBlock.into()),
            Err(Interrupted.into()),
            Ok(3),
        ]
        .into_iter();
        // One early timeout, a readiness hint with no available bytes, an
        // interrupted wait, and finally actual readiness.
        let mut readiness = [Ok(false), Ok(true), Err(Interrupted.into()), Ok(true)].into_iter();
        let count = transfer(
            Some(Instant::now() + TRANSACTION_BUDGET),
            || calls.next().unwrap(),
            |timeout| {
                assert!((1..=1000).contains(&timeout));
                readiness.next().unwrap()
            },
        );
        assert_eq!(count.unwrap(), 3);
        assert!(readiness.next().is_none());
    }

    #[test]
    fn streaming_io_and_expired_transactions_do_not_poll() {
        let mut calls = 0;
        let mut read = || {
            calls += 1;
            Err(WouldBlock.into())
        };
        let poll = |_| panic!("unexpected poll");
        assert_eq!(
            transfer(None, &mut read, poll).unwrap_err().kind(),
            WouldBlock
        );
        assert_eq!(
            transfer(Some(Instant::now()), &mut read, poll)
                .unwrap_err()
                .kind(),
            TimedOut
        );
        assert_eq!(calls, 1);
    }
}
