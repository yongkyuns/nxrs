use crate::{Error, LinkState, Session, Status};
use frames::MTU;
use ppproto::{
    pppos::{PPPoS, PPPoSAction},
    Config, Phase,
};
use sim7080::{reply, Reply};
use std::fs::File;
use std::io::{self, Read, Write};
use std::ops::Range;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

mod ffi;
mod frames;
const COMMAND: Duration = Duration::from_secs(2);
const DIAL: Duration = Duration::from_secs(120);
const NEGOTIATION: Duration = Duration::from_secs(30);
const RETRY_REQUEST: Duration = Duration::from_secs(3);
const ECHO_INTERVAL: Duration = Duration::from_secs(5);
const ECHO_MISSES: u8 = 3;
const GUARD: Duration = Duration::from_millis(1100);
static OWNED: Mutex<Lease> = Mutex::new(Lease::Available);

#[derive(Clone, Copy)]
enum Lease {
    Available,
    Active,
    Faulted,
}

/// Whether this build can establish a cellular link.
pub const LINK_AVAILABLE: bool = true;

pub fn connect(apn: &str) -> Result<impl Session, Error> {
    start(apn, None)
}

/// Maintain PPP across recoverable link failures. The callback receives each
/// status transition in task context and must complete without waiting.
pub fn connect_managed(
    apn: &str,
    notify: impl Fn(Status) + Send + Sync + 'static,
) -> Result<impl Session, Error> {
    start(apn, Some(Notify::Status(Box::new(notify))))
}

/// Keep the managed link and wake the consumer after status or ingress
/// publication. Wake runs in task context and must complete without waiting.
pub fn connect_managed_with_ingress(
    apn: &str,
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<impl Session, Error> {
    start(apn, Some(Notify::Activity(Box::new(wake))))
}

/// Maintain PPP and wake its owner on status, optionally also on ingress.
pub fn connect_managed_wake(
    apn: &str,
    ingress: bool,
    wake: impl Fn() + Send + Sync + 'static,
) -> Result<impl Session, Error> {
    start(
        apn,
        Some(if ingress {
            Notify::Activity(Box::new(wake))
        } else {
            Notify::Status(Box::new(move |_| wake()))
        }),
    )
}

enum Notify {
    Status(Box<dyn Fn(Status) + Send + Sync>),
    Activity(Box<dyn Fn() + Send + Sync>),
}

fn start(apn: &str, notify: Option<Notify>) -> Result<Link, Error> {
    let context = sim7080::context(apn).ok_or(Error::InvalidApn)?;
    let mut lease = OWNED.lock().unwrap();
    match *lease {
        Lease::Available => (),
        Lease::Active => return Err(Error::Busy),
        Lease::Faulted => return Err(Error::RecoveryRequired),
    }
    let (stop_read, stop_write) = acquisition::nuttx::pipe().map_err(io_error)?;
    let shared = Arc::new(Shared {
        state: Mutex::new(LinkState {
            status: Status::Connecting,
            interface_index: None,
            generation: 0,
        }),
        stop: AtomicBool::new(false),
        ingress: AtomicBool::new(false),
        notify,
    });
    let worker = thread::Builder::new()
        .name("cellular".into())
        .stack_size(15 * 1024)
        .spawn({
            let shared = shared.clone();
            move || {
                let result = run(&context, &shared, stop_read);
                shared.publish(match result {
                    Ok(()) => Status::Stopped,
                    Err(error) => Status::Failed(error),
                });
                *OWNED.lock().unwrap() = if result == Err(Error::RecoveryRequired) {
                    Lease::Faulted
                } else {
                    Lease::Available
                };
                result
            }
        })
        .map_err(io_error)?;
    *lease = Lease::Active;
    Ok(Link {
        shared,
        stop: Some(stop_write),
        worker: Some(worker),
        stopped: None,
    })
}

struct Shared {
    state: Mutex<LinkState>,
    stop: AtomicBool,
    ingress: AtomicBool,
    notify: Option<Notify>,
}

impl Shared {
    fn publish(&self, status: Status) {
        self.publish_route(status, None);
    }

    fn publish_route(&self, status: Status, interface_index: Option<core::num::NonZeroU32>) {
        let changed = self.state.lock().unwrap().update(status, interface_index);
        if changed {
            match &self.notify {
                Some(Notify::Status(notify)) => notify(status),
                Some(Notify::Activity(wake)) => wake(),
                None => {}
            }
        }
    }

    fn received(&self) {
        if let Some(Notify::Activity(wake)) = &self.notify {
            if !self.ingress.swap(true, Ordering::Release) {
                wake();
            }
        }
    }

    fn failed(&self, error: Error) {
        self.publish(
            if self.notify.is_some() && error != Error::RecoveryRequired {
                Status::Retrying(error)
            } else {
                Status::Failed(error)
            },
        );
    }
}

struct Link {
    shared: Arc<Shared>,
    stop: Option<File>,
    worker: Option<JoinHandle<Result<(), Error>>>,
    stopped: Option<Result<(), Error>>,
}

impl Session for Link {
    fn status(&self) -> Status {
        self.state().status
    }

    fn state(&self) -> LinkState {
        *self.shared.state.lock().unwrap()
    }

    fn take_ingress(&self) -> bool {
        self.shared.ingress.swap(false, Ordering::AcqRel)
    }

    fn stop(&mut self) -> Result<(), Error> {
        self.shared.stop.store(true, Ordering::Release);
        // Closing the writer wakes poll on the reader with POLLHUP.
        drop(self.stop.take());
        if let Some(worker) = self.worker.take() {
            self.stopped = Some(worker.join().unwrap_or_else(|_| {
                *OWNED.lock().unwrap() = Lease::Faulted;
                self.shared.publish(Status::Failed(Error::RecoveryRequired));
                Err(Error::RecoveryRequired)
            }));
        }
        self.stopped.unwrap_or(Ok(()))
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn run(context: &str, shared: &Shared, stop: File) -> Result<(), Error> {
    let mut delay = Duration::from_secs(1);
    loop {
        let mut online = false;
        let result = attempt(context, shared, &stop, &mut online);
        let Err(error) = result else { return result };
        if shared.notify.is_none() || error == Error::RecoveryRequired {
            return result;
        }
        if shared.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        shared.failed(error);
        if online {
            delay = Duration::from_secs(1);
        }
        let retry_at = Instant::now() + delay;
        while !shared.stop.load(Ordering::Acquire) {
            let remaining = retry_at.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            ffi::wait(
                None,
                None,
                Some(&stop),
                ffi::Readiness::default(),
                remaining.as_millis().max(1) as i32,
            )
            .map_err(io_error)?;
        }
        if shared.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        delay = (delay * 2).min(Duration::from_secs(30));
        shared.publish(Status::Connecting);
    }
}

fn attempt(context: &str, shared: &Shared, stop: &File, online: &mut bool) -> Result<(), Error> {
    let mut uart = ffi::open(env!("CELLULAR_DEVICE")).map_err(io_error)?;
    ffi::raw(&uart).map_err(io_error)?;
    let mut modem = Modem {
        uart: &mut uart,
        cancel: Some((&shared.stop, stop)),
    };
    let mut dialed = false;
    let result = (|| {
        modem.command(b"AT\r", Reply::Ok, COMMAND)?;
        modem.command(b"ATE0\r", Reply::Ok, COMMAND)?;
        modem.command(context.as_bytes(), Reply::Ok, COMMAND)?;
        let response = modem.command(sim7080::DIAL, Reply::Connect, DIAL);
        dialed = response != Err(Error::Rejected);
        response?;
        modem.network(shared, online)
    })();
    // A stop after a published fault joins teardown and retains that fault.
    let result = if shared.stop.load(Ordering::Acquire) {
        Ok(())
    } else {
        result
    };
    if let Err(error) = result {
        shared.failed(error);
    }
    if dialed {
        modem.cancel = None;
        // SIM7080G uses guarded escape to leave online data mode on this
        // two-wire UART. Do not release the modem until AT mode is verified.
        thread::sleep(GUARD);
        modem
            .write(b"+++", Instant::now() + COMMAND)
            .map_err(|_| Error::RecoveryRequired)?;
        thread::sleep(GUARD);
        let _ = modem.response(Reply::Ok, Instant::now() + COMMAND);
        if modem.command(b"ATH\r", Reply::Ok, COMMAND).is_err()
            && modem.command(b"AT\r", Reply::Ok, COMMAND).is_err()
        {
            return Err(Error::RecoveryRequired);
        }
    }
    result
}

struct Modem<'a> {
    uart: &'a mut File,
    cancel: Option<(&'a AtomicBool, &'a File)>,
}

impl Modem<'_> {
    fn cancelled(&self) -> bool {
        self.cancel
            .is_some_and(|(flag, _)| flag.load(Ordering::Acquire))
    }

    fn wait(
        &self,
        tun: Option<&File>,
        interest: ffi::Readiness,
        deadline: Instant,
    ) -> Result<ffi::Readiness, Error> {
        if self.cancelled() {
            return Err(Error::LinkLost);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Error::Timeout);
        }
        let ms = left.as_millis().clamp(1, i32::MAX as u128) as i32;
        let ready = ffi::wait(
            Some(self.uart),
            tun,
            self.cancel.map(|(_, fd)| fd),
            interest,
            ms,
        )
        .map_err(io_error)?;
        if self.cancelled() {
            return Err(Error::LinkLost);
        }
        Ok(ready)
    }

    fn write(&mut self, mut bytes: &[u8], deadline: Instant) -> Result<(), Error> {
        while !bytes.is_empty() {
            self.wait(
                None,
                ffi::Readiness {
                    uart_write: true,
                    ..Default::default()
                },
                deadline,
            )?;
            match self.uart.write(bytes) {
                Ok(0) => return Err(Error::Io),
                Ok(count) => bytes = &bytes[count..],
                Err(error) if retry(&error) => (),
                Err(_) => return Err(Error::Io),
            }
        }
        Ok(())
    }

    fn command(&mut self, bytes: &[u8], expected: Reply, timeout: Duration) -> Result<(), Error> {
        let deadline = Instant::now() + timeout;
        self.write(bytes, deadline)?;
        self.response(expected, deadline)
    }

    fn response(&mut self, expected: Reply, deadline: Instant) -> Result<(), Error> {
        let mut line = [0; 192];
        let mut len = 0;
        loop {
            let mut byte = [0];
            match self.uart.read(&mut byte) {
                Ok(1) => (),
                Ok(_) => return Err(Error::LinkLost),
                Err(error) if retry(&error) => {
                    self.wait(
                        None,
                        ffi::Readiness {
                            uart_read: true,
                            ..Default::default()
                        },
                        deadline,
                    )?;
                    continue;
                }
                Err(_) => return Err(Error::Io),
            }
            match byte[0] {
                b'\r' | b'\n' => {
                    if let Some(line) = line.get(..len) {
                        let reply = reply(line);
                        if reply == expected {
                            return Ok(());
                        }
                        if reply == Reply::Rejected {
                            return Err(Error::Rejected);
                        }
                    }
                    len = 0;
                }
                byte if len < line.len() => {
                    line[len] = byte;
                    len += 1;
                }
                _ => len = line.len() + 1,
            }
            if self.cancelled() || Instant::now() >= deadline {
                return Err(Error::Timeout);
            }
        }
    }

    fn network(&mut self, shared: &Shared, online: &mut bool) -> Result<(), Error> {
        let mut tun = ffi::open("/dev/tun").map_err(io_error)?;
        let interface = ffi::Interface::create(&tun).map_err(io_error)?;
        let mut ppp = PPPoS::new(Config {
            username: b"",
            password: b"",
        });
        ppp.open().map_err(|_| Error::Io)?;
        let mut rx = [0; MTU + 5];
        let mut tx = [0; frames::MAX_ENCODED];
        let mut input = [0; 512];
        let mut input_bytes = 0..0;
        let mut packet = [0; MTU];
        let mut frames = frames::Frames::default();
        let deadline = Instant::now() + NEGOTIATION;
        let mut echo_at = deadline;
        let mut echo_id = 0u8;
        let mut unanswered = 0;
        let mut request = PendingRequest {
            bytes: [0; 128],
            len: 0,
            retry_at: deadline,
        };

        let mut sending: Option<UartWrite> = None;
        let mut inbound: Option<(Range<usize>, Instant)> = None;
        // When a UART write is pending, the disjoint TUN scratch space holds
        // one control burst from ppp.poll. It needs at most three 265-byte frames.
        let mut control = 0;
        let mut closing = false;
        let mut ready = ffi::Readiness::default();
        if let PPPoSAction::Transmit(count) = ppp.poll(&mut tx, &mut rx) {
            request.record(&tx[..count])?;
            self.write(&tx[..count], Instant::now() + COMMAND)?;
        }

        loop {
            let mut now = Instant::now();
            if (!*online && !closing && now >= deadline)
                || sending.as_ref().is_some_and(|tx| now >= tx.deadline)
                || inbound
                    .as_ref()
                    .is_some_and(|(_, deadline)| now >= *deadline)
            {
                return Err(Error::Timeout);
            }
            if let Some(write) = &mut sending {
                if ready.uart_write && write.advance(self.uart, &tx)? {
                    sending = None;
                }
            }
            if sending.is_none() && control != 0 {
                let count = std::mem::take(&mut control);
                tx[..count].copy_from_slice(&packet[..count]);
                sending = Some(UartWrite::new(count, now + COMMAND));
            }
            if ready.uart_read && input_bytes.is_empty() {
                input_bytes = 0..read_ready(self.uart, &mut input)?.map_or(0, <[u8]>::len);
            }
            while !closing && control == 0 {
                if let Some((range, _)) = &inbound {
                    if !ready.tun_write || !write_packet(&mut tun, &rx[range.clone()])? {
                        break;
                    }
                    inbound = None;
                    ready.tun_read = true; // Ingress can create an immediate response.
                    shared.received();
                }
                let Some(index) = input_bytes.next() else {
                    break;
                };
                let Some(frame) = frames.push(input[index])? else {
                    continue;
                };
                ppp.consume(frame, &mut rx);
                let output: &mut [u8] = if sending.is_some() {
                    &mut packet
                } else {
                    &mut tx
                };
                match ppp.poll(output, &mut rx) {
                    PPPoSAction::Transmit(count) => {
                        if !*online {
                            request.record(&output[..count])?;
                            // Complete the bounded negotiation reply before bringing TUN up.
                            self.write(&output[..count], deadline.min(now + COMMAND))?;
                            now = Instant::now();
                        } else if sending.is_some() {
                            control = count;
                        } else {
                            sending = Some(UartWrite::new(count, now + COMMAND));
                        }
                    }
                    PPPoSAction::Received(range) if *online => {
                        inbound = Some((range, now + COMMAND));
                        ready.tun_write = true;
                    }
                    PPPoSAction::EchoReply(id) if *online && id == echo_id => unanswered = 0,
                    _ => (),
                }
                let status = ppp.status();
                // Flush a peer's final control reply before publishing link loss.
                closing = status.phase == Phase::Dead || (*online && status.ipv4.is_none());
                if !*online && status.phase == Phase::Open {
                    if now >= deadline {
                        return Err(Error::Timeout);
                    }
                    let ipv4 = status.ipv4.ok_or(Error::Rejected)?;
                    let address = ipv4.address.ok_or(Error::Rejected)?;
                    // A peer may omit its address. TUN carries IPv4 without ARP.
                    interface
                        .bring_up(address, ipv4.peer_address.unwrap_or(address))
                        .map_err(io_error)?;
                    *online = true;
                    ready.tun_read = true;
                    echo_at = now + ECHO_INTERVAL;
                    shared.publish_route(Status::Online { address }, interface.index());
                }
            }

            if closing && sending.is_none() {
                return Err(Error::LinkLost);
            }
            if sending.is_none() && !closing {
                if *online && now >= echo_at {
                    if unanswered == ECHO_MISSES {
                        return Err(Error::LinkLost);
                    }
                    echo_id = echo_id.wrapping_add(1);
                    let count = ppp
                        .echo_request(echo_id, &mut tx)
                        .map_err(|_| Error::Io)?
                        .ok_or(Error::LinkLost)?;
                    sending = Some(UartWrite::new(count, now + COMMAND));
                    unanswered += 1;
                    echo_at = now + ECHO_INTERVAL;
                } else if !*online && now >= request.retry_at {
                    self.write(&request.bytes[..request.len], deadline.min(now + COMMAND))?;
                    now = Instant::now();
                    request.retry_at = now + RETRY_REQUEST;
                } else if *online && ready.tun_read {
                    // TUN gives priority to its pending ingress response.
                    if let Some(bytes) = read_ready(&mut tun, &mut packet)? {
                        let count = ppp.send(bytes, &mut tx).map_err(|_| Error::Io)?;
                        sending = Some(UartWrite::new(count, now + COMMAND));
                    }
                }
            }

            let mut until = if closing || *online {
                now + COMMAND
            } else {
                deadline
            };
            if let Some(write) = &sending {
                until = until.min(write.deadline);
            } else if *online {
                until = echo_at;
            } else {
                until = until.min(request.retry_at);
            }
            if let Some((_, deadline)) = &inbound {
                until = until.min(*deadline);
            }
            let interest = ffi::Readiness {
                uart_read: !closing && control == 0 && inbound.is_none(),
                uart_write: sending.is_some(),
                tun_read: *online && !closing && sending.is_none(),
                tun_write: !closing && inbound.is_some(),
            };
            ready = match self.wait((*online).then_some(&tun), interest, until) {
                Ok(ready) => ready,
                Err(Error::Timeout) => ffi::Readiness::default(),
                Err(error) => return Err(error),
            };
        }
    }
}

struct UartWrite {
    bytes: Range<usize>,
    deadline: Instant,
}

impl UartWrite {
    fn new(count: usize, deadline: Instant) -> Self {
        Self {
            bytes: 0..count,
            deadline,
        }
    }

    fn advance(&mut self, uart: &mut File, buffer: &[u8]) -> Result<bool, Error> {
        match uart.write(&buffer[self.bytes.clone()]) {
            Ok(0) => Err(Error::Io),
            Ok(count) => {
                self.bytes.start += count;
                Ok(self.bytes.is_empty())
            }
            Err(error) if retry(&error) => Ok(false),
            Err(_) => Err(Error::Io),
        }
    }
}

fn write_packet(tun: &mut File, packet: &[u8]) -> Result<bool, Error> {
    match tun.write(packet) {
        Ok(count) if count == packet.len() => Ok(true),
        Err(error) if retry(&error) => Ok(false),
        _ => Err(Error::Io),
    }
}

// `ppproto` drives framing and negotiation but leaves retry timing to I/O.
// Retain one originating control request, never a burst of peer responses.
struct PendingRequest {
    bytes: [u8; 128],
    len: usize,
    retry_at: Instant,
}

impl PendingRequest {
    fn record(&mut self, burst: &[u8]) -> Result<(), Error> {
        if let Some(request) = frames::last_request(burst) {
            self.bytes
                .get_mut(..request.len())
                .ok_or(Error::Io)?
                .copy_from_slice(request);
            self.len = request.len();
            self.retry_at = Instant::now() + RETRY_REQUEST;
        }
        Ok(())
    }
}

fn retry(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

fn read_ready<'a>(file: &mut File, buffer: &'a mut [u8]) -> Result<Option<&'a [u8]>, Error> {
    match file.read(buffer) {
        Ok(0) => Err(Error::LinkLost),
        Ok(count) => Ok(Some(&buffer[..count])),
        Err(error) if retry(&error) => Ok(None),
        Err(_) => Err(Error::Io),
    }
}

fn io_error(_: io::Error) -> Error {
    Error::Io
}
