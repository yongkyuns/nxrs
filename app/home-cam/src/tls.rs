//! One TLS owner; capture uses only try-lock transfers of bounded owned data.
use crate::{microphone::Microphone, update::StagedImage, Error};
use camera::{Capture, Frame};
use media_stream::{HttpSession, Metadata, Options, Progress, ServerStats};
use std::io::{self, Read};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc, Condvar, Mutex, MutexGuard, TryLockError,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Allow the TLS owner to service its current connection between time I/O
/// and handshake steps. An error cancels the exchange.
pub type RefreshStep<'a> = &'a mut dyn FnMut() -> Result<(), ::tls::Error>;
/// Optional TLS owner storage for a pinned time channel. Absent during
/// initial configuration; available for reuse on subsequent calls.
pub type TimeChannel<'id, 'slot> = Option<&'slot mut Option<::tls::Connection<'id>>>;

/// Product-owned, approved enrollment. Construct this on the TLS thread.
/// `time` must be bounded and supply a currently authenticated observation,
/// accounting for its original age; recreating a lease cannot renew stale UTC.
/// Called at startup/admission and roughly once per second during a session.
/// A network time source calls the supplied step between I/O and crypto steps.
pub struct TlsIdentity<T> {
    pub identity: ::tls::Identity,
    pub policy: ::tls::CertificatePolicy,
    pub own: Vec<u8>,
    pub issuer: Vec<u8>,
    pub approved_peer: Vec<u8>,
    pub revocations: Vec<u8>,
    pub time: T,
}
struct Context<'id, T> {
    identity: &'id ::tls::Identity,
    channel: Option<::tls::Connection<'id>>,
    time: T,
    request_timeout: Duration,
    logs: Option<logging::SystemLogReader>,
}
#[derive(Clone, Copy, Debug)]
pub struct TlsOptions {
    pub stack_bytes: usize,
    pub poll_interval: Duration,
}
impl Default for TlsOptions {
    fn default() -> Self {
        Self {
            // Unoptimized 64-bit host SDK fixtures exceeded 64 KiB during
            // enrollment. Keep that ABI/debug budget separate from release
            // firmware, whose measured reservation covers both TLS record sizes.
            stack_bytes: if usize::BITS == 64 && cfg!(debug_assertions) {
                128 * 1024
            } else if usize::BITS == 64 || cfg!(debug_assertions) {
                64 * 1024
            } else {
                32 * 1024
            },
            poll_interval: Duration::from_millis(2),
        }
    }
}
#[derive(Clone, Copy, Debug, Default)]
pub struct TlsStats {
    pub handshakes: u64,
    pub failures: u64,
    pub skipped_busy: u64,
    pub last_failure: Option<::tls::Error>,
}
struct Packet<B> {
    bytes: B,
    frame: Option<(u64, Capture)>,
    metadata: Box<[u8]>,
    description: Option<(u64, usize, &'static str)>,
    epoch: usize,
}
struct State<B, S> {
    startup: Option<Result<(), Error>>,
    update: Option<crate::update::Update<S>>,
    microphone_origin: Option<Instant>,
    pending: Option<Packet<B>>,
    returned: Option<Packet<B>>,
    ready_after: Option<u64>,
    clock: Option<(u64, Instant)>,
    stream: ServerStats,
    tls: TlsStats,
    progress: Progress,
    worker_now: u64,
}
struct Shared<B, S> {
    state: Mutex<State<B, S>>,
    started: Condvar,
    // Even generations are offline. Transitions cannot be lost when an
    // offline/online cycle occurs during a synchronous native call.
    epoch: AtomicUsize,
    stop: AtomicBool,
    failed: AtomicBool,
}
// A failed or unwinding initializer must publish before the owner can join.
struct Starting<'a, B, S> {
    shared: &'a Shared<B, S>,
    armed: bool,
}
impl<B, S> Starting<'_, B, S> {
    fn publish(&mut self, result: Result<(), Error>) {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .startup = Some(result);
        self.armed = false;
        self.shared.started.notify_one();
    }
}
impl<B, S> Drop for Starting<'_, B, S> {
    fn drop(&mut self) {
        if self.armed {
            self.publish(Err(Error::Worker));
        }
    }
}

pub struct Worker<B, S = boot::Staged> {
    shared: Arc<Shared<B, S>>,
    thread: Option<JoinHandle<()>>,
    free: Option<Packet<B>>,
    last_now: Option<u64>,
    epoch: usize,
    stats: (ServerStats, TlsStats),
    skipped_busy: u64,
}
impl<B, S> Worker<B, S> {
    pub fn enable_updates(&mut self, update: crate::update::Update<S>) -> Result<(), Error> {
        if self.last_now.is_some() || self.stopped() {
            return Err(Error::Worker);
        }
        let mut state = lock(&self.shared);
        if state.update.is_some() {
            return Err(Error::Worker);
        }
        state.update = Some(update);
        Ok(())
    }
    pub fn enable_microphone(&mut self, origin: Instant) -> Result<(), Error> {
        if !audio::AVAILABLE || self.last_now.is_some() || self.stopped() {
            return Err(Error::Tls(::tls::Error::InvalidInput));
        }
        let mut state = lock(&self.shared);
        if state.microphone_origin.is_some() {
            return Err(Error::Worker);
        }
        state.microphone_origin = Some(origin);
        Ok(())
    }
    pub fn stats(&self) -> (ServerStats, TlsStats) {
        let mut stats = self.stats;
        stats.1.skipped_busy = self.skipped_busy;
        stats
    }
    pub fn stopped(&self) -> bool {
        self.shared.stop.load(Ordering::Acquire)
            || self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
    pub fn stop(&mut self) -> Result<(), Error> {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            if thread.join().is_err() {
                self.shared.failed.store(true, Ordering::Release);
            }
        }
        let state = lock(&self.shared);
        self.stats = (state.stream, state.tls);
        if self.shared.failed.load(Ordering::Acquire) {
            Err(Error::Worker)
        } else {
            Ok(())
        }
    }
    fn refuse(&self, error: ::tls::Error) -> Error {
        self.shared.stop.store(true, Ordering::Release);
        self.wake();
        Error::Tls(error)
    }
    fn fail(&self) -> Error {
        self.shared.failed.store(true, Ordering::Release);
        self.shared.stop.store(true, Ordering::Release);
        self.wake();
        Error::Worker
    }
    fn wake(&self) {
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
    }
}
impl<B, S> Drop for Worker<B, S> {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
impl<B: AsRef<[u8]> + AsMut<[u8]>, S: StagedImage> Worker<B, S> {
    pub fn spawn<
        T: for<'id> FnMut(
                &'id ::tls::Identity,
                TimeChannel<'id, '_>,
                RefreshStep<'_>,
            ) -> Result<::tls::TimeLease, ::tls::Error>
            + 'static,
    >(
        listener: TcpListener,
        mut outgoing: B,
        mut handoff: B,
        options: Options,
        resources: TlsOptions,
        initialize: impl FnOnce() -> Result<TlsIdentity<T>, Error> + Send + 'static,
    ) -> Result<Self, Error>
    where
        B: Send + 'static,
    {
        if outgoing.as_ref().is_empty()
            || outgoing.as_ref().len() != handoff.as_ref().len()
            || handoff.as_ref().len() != handoff.as_mut().len()
            || outgoing.as_ref().len() != outgoing.as_mut().len()
            || resources.stack_bytes < 16384
            || !(Duration::from_millis(1)..=Duration::from_millis(100))
                .contains(&resources.poll_interval)
        {
            return Err(Error::Tls(::tls::Error::InvalidInput));
        }
        // Validate HTTP resources before starting capture or a native owner.
        let options = Options {
            write_budget: ::tls::RECORD_BYTES,
            ..options
        };
        let http = HttpSession::<TcpStream, _>::new(outgoing, options).map_err(Error::Network)?;
        listener.set_nonblocking(true).map_err(Error::Network)?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                startup: None,
                update: None,
                microphone_origin: None,
                pending: None,
                returned: None,
                ready_after: None,
                clock: None,
                stream: ServerStats::default(),
                tls: TlsStats::default(),
                progress: Progress::default(),
                worker_now: 0,
            }),
            started: Condvar::new(),
            epoch: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
            failed: AtomicBool::new(false),
        });
        let worker = shared.clone();
        let thread = thread::Builder::new()
            .name("camera-tls".into())
            .stack_size(resources.stack_bytes)
            .spawn(move || {
                let mut starting = Starting {
                    shared: &worker,
                    armed: true,
                };
                let context = initialize().and_then(|mut context| {
                    let time = (context.time)(&context.identity, None, &mut || {
                        thread::sleep(resources.poll_interval);
                        Ok(())
                    })
                    .map_err(Error::Tls)?;
                    context
                        .identity
                        .configure(
                            ::tls::Certificates {
                                policy: &context.policy,
                                own: &context.own,
                                issuer: &context.issuer,
                                approved_peer: &context.approved_peer,
                                revocations: &context.revocations,
                            },
                            &time,
                        )
                        .map_err(Error::Tls)?;
                    // The SDK owns its parsed, validated enrollment. Release
                    // the input DER buffers before capture starts.
                    Ok((context.identity, context.time))
                });
                let (identity, time) = match context {
                    Ok(context) => {
                        starting.publish(Ok(()));
                        context
                    }
                    Err(error) => {
                        starting.publish(Err(error));
                        return;
                    }
                };
                run(
                    &worker,
                    listener,
                    http,
                    resources,
                    Context {
                        identity: &identity,
                        channel: None,
                        time,
                        request_timeout: Duration::from_millis(options.request_timeout_ms),
                        logs: match logging::open_system_log() {
                            Ok(reader) => Some(reader),
                            Err(error) => {
                                logging::log::warn!("CAMERA_LOG_READER error={error}");
                                None
                            }
                        },
                    },
                );
            })
            .map_err(|_| Error::Worker)?;
        // The worker publishes the result once, including on unwind. This
        // startup predicate shares the existing mailbox and is never used in
        // the capture loop.
        let result = {
            let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut state = shared
                .started
                .wait_while(state, |state| state.startup.is_none())
                .unwrap_or_else(|e| e.into_inner());
            state.startup.take().expect("published startup result")
        };
        match result {
            Ok(()) => Ok(Self {
                shared,
                thread: Some(thread),
                free: Some(Packet {
                    bytes: handoff,
                    frame: None,
                    metadata: vec![0; media_stream::MAX_METADATA_BYTES].into_boxed_slice(),
                    description: None,
                    epoch: 0,
                }),
                last_now: None,
                epoch: 0,
                stats: Default::default(),
                skipped_busy: 0,
            }),
            Err(error) => {
                let _ = thread.join();
                Err(error)
            }
        }
    }
    pub fn poll(
        &mut self,
        now: u64,
        online: bool,
        frame: Option<Frame<'_>>,
        metadata: Option<Metadata<'_>>,
    ) -> Result<Progress, Error> {
        if self.stopped() || self.thread.as_ref().is_none_or(JoinHandle::is_finished) {
            return Err(Error::Worker);
        }
        if self.last_now.is_some_and(|last| now < last) {
            return Err(self.refuse(::tls::Error::Time));
        }
        self.last_now = Some(now);
        let observed = Instant::now();
        if online != (self.epoch & 1 != 0) {
            self.epoch = match self.epoch.checked_add(1) {
                Some(v) => v,
                None => {
                    self.shared.failed.store(true, Ordering::Release);
                    self.shared.stop.store(true, Ordering::Release);
                    self.wake();
                    return Err(Error::Worker);
                }
            };
            self.shared.epoch.store(self.epoch, Ordering::Release);
            self.wake();
        }
        let mut progress = Progress::default();
        // No waiting or spinning behind a preempted TLS worker.
        let ready_after = match self.shared.state.try_lock() {
            Ok(mut state) => {
                state.clock = Some((now, observed));
                self.stats = (state.stream, state.tls);
                progress = std::mem::take(&mut state.progress);
                if self.free.is_none() {
                    self.free = state.returned.take();
                }
                state.ready_after
            }
            Err(TryLockError::WouldBlock) => None,
            Err(TryLockError::Poisoned(_)) => return Err(self.fail()),
        };
        if !online {
            return Ok(Progress::default());
        }
        // While a JPEG is being sent, capture retains the latest frame. Wait
        // for the writer to be ready before copying that frame into its handoff.
        let Some(frame) = frame.filter(|f| ready_after.is_some_and(|after| f.sequence > after))
        else {
            return Ok(progress);
        };
        let Some(mut packet) = self.free.take() else {
            self.skipped_busy = self.skipped_busy.saturating_add(1);
            return Ok(progress);
        };
        packet.description = None;
        packet.epoch = self.epoch;
        // Copy outside the mailbox lock; the worker owns only transferred data.
        if frame.bytes.len() != frame.capture.len || frame.bytes.len() > packet.bytes.as_mut().len()
        {
            self.free = Some(packet);
            return Err(self.refuse(::tls::Error::Capacity));
        }
        packet.bytes.as_mut()[..frame.bytes.len()].copy_from_slice(frame.bytes);
        packet.frame = Some((frame.sequence, frame.capture));
        if let Some(metadata) = metadata {
            if metadata.bytes.len() > packet.metadata.len() {
                self.free = Some(packet);
                return Err(self.refuse(::tls::Error::Capacity));
            }
            packet.metadata[..metadata.bytes.len()].copy_from_slice(metadata.bytes);
            packet.description = Some((
                metadata.revision,
                metadata.bytes.len(),
                metadata.content_type,
            ));
        }
        match self.shared.state.try_lock() {
            Ok(mut state) => {
                state.clock = Some((now, observed));
                state.pending = Some(packet);
            }
            Err(TryLockError::WouldBlock) => {
                self.free = Some(packet);
                return Ok(progress);
            }
            Err(TryLockError::Poisoned(_)) => {
                self.free = Some(packet);
                return Err(self.fail());
            }
        }
        self.wake();
        Ok(progress)
    }
}

fn lock<B, S>(shared: &Shared<B, S>) -> MutexGuard<'_, State<B, S>> {
    shared.state.lock().unwrap_or_else(|e| {
        shared.failed.store(true, Ordering::Release);
        shared.stop.store(true, Ordering::Release);
        e.into_inner()
    })
}
fn current<B, S>(shared: &Shared<B, S>, epoch: usize) -> bool {
    !shared.stop.load(Ordering::Acquire) && shared.epoch.load(Ordering::Acquire) == epoch
}
fn now<B, S>(shared: &Shared<B, S>) -> u64 {
    let mut state = lock(shared);
    let next = state.clock.map_or(0, |(ms, at)| {
        ms.saturating_add(at.elapsed().as_millis().min(u64::MAX as u128) as u64)
    });
    state.worker_now = state.worker_now.max(next);
    state.worker_now
}
#[derive(Default)]
struct Counters {
    tls: TlsStats,
    busy: u64,
}
fn reject_busy(listener: &TcpListener, counters: &mut Counters) {
    if let Ok((socket, _)) = listener.accept() {
        drop(socket);
        counters.busy = counters.busy.saturating_add(1);
    }
}
fn publish<B, S, W: std::io::Read + std::io::Write>(
    state: &mut State<B, S>,
    http: &HttpSession<W, B>,
    counters: &Counters,
) where
    B: AsRef<[u8]> + AsMut<[u8]>,
{
    state.stream = http.stats();
    state.stream.rejected_busy = state.stream.rejected_busy.saturating_add(counters.busy);
    state.tls = counters.tls;
    state.ready_after = http.next_frame_after();
}
fn run<
    B: AsRef<[u8]> + AsMut<[u8]>,
    S: StagedImage,
    T: for<'id> FnMut(
        &'id ::tls::Identity,
        TimeChannel<'id, '_>,
        RefreshStep<'_>,
    ) -> Result<::tls::TimeLease, ::tls::Error>,
>(
    shared: &Shared<B, S>,
    listener: TcpListener,
    mut http: HttpSession<TcpStream, B>,
    resources: TlsOptions,
    mut context: Context<'_, T>,
) {
    let mut counters = Counters::default();
    let mut last_epoch = 0;
    while !shared.stop.load(Ordering::Acquire) {
        let epoch = shared.epoch.load(Ordering::Acquire);
        if epoch != last_epoch {
            context.channel = None;
            last_epoch = epoch;
        }
        let clock_ready = lock(shared).clock.is_some();
        if epoch & 1 != 0 && clock_ready {
            match listener.accept() {
                Ok((socket, _)) => {
                    let (next, result) = serve(
                        shared,
                        &listener,
                        socket,
                        http,
                        resources,
                        &mut context,
                        epoch,
                        &mut counters,
                    );
                    http = next;
                    if let Err(error) = result {
                        counters.tls.failures = counters.tls.failures.saturating_add(1);
                        counters.tls.last_failure = Some(error);
                    }
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::Interrupted
                            // A queued peer may disappear during enrollment
                            // replacement. The listener itself remains usable.
                            | std::io::ErrorKind::NotConnected
                            | std::io::ErrorKind::ConnectionAborted
                            | std::io::ErrorKind::ConnectionReset
                    ) => {}
                Err(_) => {
                    shared.failed.store(true, Ordering::Release);
                    shared.stop.store(true, Ordering::Release);
                }
            }
        }
        let mut state = lock(shared);
        // Offline, handshake and failed peers cannot retain the sole handoff.
        if let Some(packet) = state.pending.take() {
            state.returned = Some(packet);
        }
        state.progress.active = false;
        publish(&mut state, &http, &counters);
        drop(state);
        if !shared.stop.load(Ordering::Acquire) {
            thread::park_timeout(resources.poll_interval);
        }
    }
}
// Keep the bounded maintenance workspace out of the normal media/handshake
// stack frame, including in unoptimized fixture builds.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn serve_maintenance<
    'id,
    B,
    S: StagedImage,
    T: for<'peer> FnMut(
        &'peer ::tls::Identity,
        TimeChannel<'peer, '_>,
        RefreshStep<'_>,
    ) -> Result<::tls::TimeLease, ::tls::Error>,
>(
    shared: &Shared<B, S>,
    resources: TlsOptions,
    context: &mut Context<'id, T>,
    epoch: usize,
    counters: &Counters,
    stats: ServerStats,
    update: &crate::update::Update<S>,
    connection: &mut ::tls::Connection<'id>,
) -> Result<(), ::tls::Error> {
    use telemetry::maintenance as wire;
    // The authenticated TLS owner already holds the only media connection.
    // Keep the exchange within one deadline and revalidate time on slow peers.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut refreshed = Instant::now();
    let mut check = |connection: &mut ::tls::Connection<'_>| -> io::Result<()> {
        if !current(shared, epoch) || Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if refreshed.elapsed() >= Duration::from_secs(1) {
            let time = (context.time)(context.identity, Some(&mut context.channel), &mut || {
                if Instant::now() >= deadline {
                    return Err(::tls::Error::Time);
                }
                if !current(shared, epoch) {
                    return Err(::tls::Error::Io);
                }
                thread::park_timeout(resources.poll_interval);
                Ok(())
            })
            .map_err(|_| io::ErrorKind::PermissionDenied)?;
            connection
                .refresh_time(time)
                .map_err(|_| io::ErrorKind::PermissionDenied)?;
            refreshed = Instant::now();
        }
        thread::park_timeout(resources.poll_interval);
        Ok(())
    };
    let result = (|| -> io::Result<()> {
        let command = match wire::receive(connection, &mut check) {
            Ok(command) => command,
            Err(error) if error.kind() == io::ErrorKind::InvalidInput => {
                return wire::reply(connection, wire::REJECTED, &mut check)
            }
            Err(error) => return Err(error),
        };
        match command {
            wire::Command::Diagnostics => {
                let Some(reader) = context.logs.as_mut() else {
                    return wire::reply(connection, wire::REJECTED, &mut check);
                };
                logging::log::info!(
                    "CAMERA_DIAGNOSTICS frames={} errors={} tls_handshakes={} tls_failures={} busy={}",
                    stats.frames_completed, stats.errors, counters.tls.handshakes,
                    counters.tls.failures, counters.busy
                );
                match execution::probe::snapshot() {
                    Ok(snapshot) => {
                        let heap = snapshot.heap;
                        logging::log::info!(
                            "CAMERA_HEAP total={} used={} free={} largest={} peak={}",
                            heap.total_bytes,
                            heap.used_bytes,
                            heap.free_bytes,
                            heap.largest_free_block_bytes,
                            heap.peak_used_bytes
                        );
                        if let Some(heap) = snapshot.kernel_heap {
                            logging::log::info!(
                                "CAMERA_KERNEL_HEAP total={} free={} largest={}",
                                heap.total_bytes,
                                heap.free_bytes,
                                heap.largest_free_block_bytes
                            );
                        }
                        if let Some(stack) = snapshot.stack {
                            logging::log::info!(
                                "CAMERA_TLS_STACK reserved={} peak={}",
                                stack.reserved_bytes,
                                stack.used_high_water_bytes
                            );
                        }
                    }
                    Err(error) => {
                        logging::log::warn!("CAMERA_RESOURCE_SNAPSHOT error={error:?}")
                    }
                }
                wire::reply(connection, wire::OK, &mut check)?;
                let mut stream = telemetry::logs::Stream::<128>::default();
                for _ in 0..wire::MAX_LOG_FRAMES {
                    check(connection)?;
                    if !stream.offer_syslog(Instant::now(), |bytes| reader.read(bytes))? {
                        break;
                    }
                    while stream.in_flight() {
                        check(connection)?;
                        stream.service(connection, Instant::now())?;
                    }
                }
                wire::reply(connection, wire::END, &mut check)?;
            }
            wire::Command::Info | wire::Command::Debug => {
                wire::reply(connection, wire::OK, &mut check)?;
                logging::log::set_max_level(match command {
                    wire::Command::Debug => logging::log::LevelFilter::Debug,
                    _ => logging::log::LevelFilter::Info,
                });
                logging::log::info!("CAMERA_MAINTENANCE level={:?}", command);
            }
            wire::Command::Reboot => {
                wire::reply(connection, wire::OK, &mut check)?;
                logging::log::info!("CAMERA_MAINTENANCE reboot");
                update.request_reboot();
            }
        }
        Ok(())
    })();
    result.map_err(|_| ::tls::Error::Io)
}

#[allow(clippy::too_many_arguments)]
fn serve<
    B: AsRef<[u8]> + AsMut<[u8]>,
    S: StagedImage,
    T: for<'id> FnMut(
        &'id ::tls::Identity,
        TimeChannel<'id, '_>,
        RefreshStep<'_>,
    ) -> Result<::tls::TimeLease, ::tls::Error>,
>(
    shared: &Shared<B, S>,
    listener: &TcpListener,
    socket: TcpStream,
    storage: HttpSession<TcpStream, B>,
    resources: TlsOptions,
    context: &mut Context<'_, T>,
    epoch: usize,
    counters: &mut Counters,
) -> (HttpSession<TcpStream, B>, Result<(), ::tls::Error>) {
    let mut wait = || {
        if !current(shared, epoch) {
            return Err(::tls::Error::Io);
        }
        thread::park_timeout(resources.poll_interval);
        Ok(())
    };
    let connection = (context.time)(context.identity, Some(&mut context.channel), &mut wait)
        .and_then(|time| context.identity.accept(socket, time));
    let mut connection = match connection {
        Ok(v) => v,
        Err(e) => return (storage, Err(e)),
    };
    loop {
        if !current(shared, epoch) {
            return (storage, Ok(()));
        }
        reject_busy(listener, counters);
        match connection.poll() {
            Ok(true) => break,
            Ok(false) => thread::park_timeout(resources.poll_interval),
            Err(error) => return (storage, Err(error)),
        }
    }
    counters.tls.handshakes = counters.tls.handshakes.saturating_add(1);
    // Multiplex only after exact enrolled-peer authentication. Preserve GET's
    // inspected prefix for the existing HTTP parser; no extra TLS context.
    let (update, microphone_origin) = {
        let state = lock(shared);
        (state.update.clone(), state.microphone_origin)
    };
    let request_now = now(shared);
    let deadline = Instant::now() + context.request_timeout;
    let mut prefix = [0; 4];
    let mut used = 0;
    while update.is_some() && used < prefix.len() {
        if !current(shared, epoch) {
            return (storage, Ok(()));
        }
        if Instant::now() >= deadline {
            return (storage, Err(::tls::Error::Io));
        }
        match connection.read(&mut prefix[used..]) {
            Ok(0) => return (storage, Ok(())),
            Ok(n) => used += n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                thread::park_timeout(resources.poll_interval)
            }
            Err(_) => return (storage, Err(::tls::Error::Io)),
        }
    }
    if used == prefix.len() && &prefix == telemetry::maintenance::REQUEST {
        let Some(update) = update
            .as_ref()
            .filter(|u| !u.ready() && !u.reboot_requested())
        else {
            return (storage, Err(::tls::Error::InvalidInput));
        };
        let result = serve_maintenance(
            shared,
            resources,
            context,
            epoch,
            counters,
            storage.stats(),
            update,
            &mut connection,
        );
        return (storage, result);
    }
    if used == prefix.len() && &prefix == firmware_update::INFO_REQUEST {
        let Some(version) = update.and_then(|update| update.version()) else {
            return (storage, Err(::tls::Error::InvalidInput));
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        let result = firmware_update::send_version(&mut connection, version, |_| {
            if !current(shared, epoch) {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            thread::park_timeout(resources.poll_interval);
            Ok(())
        });
        return (storage, result.map_err(|_| ::tls::Error::Io));
    }
    if used == prefix.len() && &prefix == firmware_update::REQUEST {
        let Some(update) = update.filter(|v| !v.ready() && !v.reboot_requested()) else {
            return (storage, Err(::tls::Error::InvalidInput));
        };
        let mut refreshed = Instant::now();
        let received = update.receive(&mut connection, |connection, deadline, stalled| {
            if !current(shared, epoch) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if refreshed.elapsed() >= Duration::from_secs(1) {
                let time =
                    (context.time)(context.identity, Some(&mut context.channel), &mut || {
                        if Instant::now() >= deadline {
                            return Err(::tls::Error::Time);
                        }
                        wait()
                    })
                    .map_err(|_| io::ErrorKind::PermissionDenied)?;
                connection
                    .refresh_time(time)
                    .map_err(|_| io::ErrorKind::PermissionDenied)?;
                refreshed = Instant::now();
            }
            if stalled {
                thread::park_timeout(resources.poll_interval);
            }
            // A network time refresh may itself consume the remaining budget.
            if !current(shared, epoch) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            Ok(())
        });
        return match received {
            Ok(()) => (storage, Ok(())),
            Err(_) => (storage, Err(::tls::Error::Io)),
        };
    }
    let mut http = storage.retire();
    if microphone_origin.is_some() {
        http.accept_with_microphone_control(connection, request_now, &prefix[..used]);
    } else {
        http.accept_with_prefix(connection, request_now, &prefix[..used]);
    }
    let mut microphone = None;
    let mut refreshed = Instant::now();
    let result = loop {
        if !current(shared, epoch) {
            break Ok(());
        }
        if refreshed.elapsed() >= Duration::from_secs(1) && http.ready_for_frame() {
            let result = (context.time)(context.identity, Some(&mut context.channel), &mut || {
                if !poll_media(
                    shared,
                    listener,
                    &mut http,
                    epoch,
                    counters,
                    microphone_origin,
                    &mut microphone,
                )?
                .active
                {
                    return Err(::tls::Error::Io);
                }
                thread::park_timeout(resources.poll_interval);
                Ok(())
            })
            .and_then(|time| {
                http.transport_mut()
                    .ok_or(::tls::Error::Io)?
                    .refresh_time(time)
            });
            if let Err(error) = result {
                break if current(shared, epoch) && http.transport_mut().is_some() {
                    Err(error)
                } else {
                    Ok(())
                };
            }
            refreshed = Instant::now();
        }
        let progress = match poll_media(
            shared,
            listener,
            &mut http,
            epoch,
            counters,
            microphone_origin,
            &mut microphone,
        ) {
            Ok(progress) if progress.active => progress,
            Ok(_) => break Ok(()),
            Err(error) => break Err(error),
        };
        // A published image wakes this worker. Between frames there is no
        // need to poll the mailbox at the socket-backpressure interval.
        if progress.bytes_written == 0 {
            let wait = if http.ready_for_frame() && microphone.is_none() {
                resources.poll_interval.max(Duration::from_millis(20))
            } else {
                resources.poll_interval
            };
            thread::park_timeout(wait);
        }
    };
    let storage = http.retire();
    let retired = microphone.as_mut().map_or(Ok(()), Microphone::stop);
    (storage, result.and(retired))
}

fn poll_media<B: AsRef<[u8]> + AsMut<[u8]>, S>(
    shared: &Shared<B, S>,
    listener: &TcpListener,
    http: &mut HttpSession<::tls::Connection<'_>, B>,
    epoch: usize,
    counters: &mut Counters,
    microphone_origin: Option<Instant>,
    microphone: &mut Option<Microphone>,
) -> Result<Progress, ::tls::Error> {
    if !current(shared, epoch) {
        return Ok(Progress::default());
    }
    reject_busy(listener, counters);
    if let Some(state) = http.microphone_change() {
        let applied = if state.muted {
            if let Some(mut capture) = microphone.take() {
                capture.stop()?;
            }
            true
        } else {
            if microphone.is_none() {
                let origin = microphone_origin.ok_or(::tls::Error::InvalidInput)?;
                *microphone = Some(Microphone::start(origin)?);
            }
            microphone.as_mut().ok_or(::tls::Error::Io)?.ready()?
        };
        if applied && !http.confirm_microphone_state(state) {
            return Err(::tls::Error::Io);
        }
    } else if http.audio_requested() {
        microphone.as_mut().ok_or(::tls::Error::Io)?.ready()?;
    }
    let packet = lock(shared).pending.take();
    let input = packet.as_ref().filter(|p| p.epoch == epoch);
    let frame = input.and_then(|p| {
        p.frame.map(|(sequence, capture)| Frame {
            sequence,
            capture,
            bytes: &p.bytes.as_ref()[..capture.len],
        })
    });
    let metadata = input.and_then(|p| {
        p.description
            .map(|(revision, length, content_type)| Metadata {
                revision,
                content_type,
                bytes: &p.metadata[..length],
            })
    });
    let audio = microphone.as_ref().and_then(Microphone::block);
    let progress = http.poll_media(now(shared), frame, metadata, audio);
    if progress.audio_accepted {
        if let Some(microphone) = microphone {
            microphone.accepted();
        }
    }
    let mut state = lock(shared);
    if let Some(packet) = packet {
        state.returned = Some(packet);
    }
    publish(&mut state, http, counters);
    state.progress.active = progress.active;
    state.progress.bytes_written = state
        .progress
        .bytes_written
        .saturating_add(progress.bytes_written);
    state.progress.frame_accepted |= progress.frame_accepted;
    state.progress.audio_accepted |= progress.audio_accepted;
    state.progress.frames_completed = state
        .progress
        .frames_completed
        .saturating_add(progress.frames_completed);
    Ok(progress)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initializer_error_or_unwind_cannot_strand_startup() {
        for unwind in [false, true] {
            let result = Worker::<_, boot::Staged>::spawn::<
                for<'id> fn(
                    &'id ::tls::Identity,
                    TimeChannel<'id, '_>,
                    RefreshStep<'_>,
                ) -> Result<::tls::TimeLease, ::tls::Error>,
            >(
                TcpListener::bind("127.0.0.1:0").unwrap(),
                [0; 4],
                [0; 4],
                Options::default(),
                TlsOptions {
                    stack_bytes: 65536,
                    poll_interval: Duration::from_millis(1),
                },
                move || {
                    if unwind {
                        panic!("initializer witness");
                    }
                    Err(Error::Tls(::tls::Error::Unsupported))
                },
            );
            assert!(matches!(
                result,
                Err(Error::Worker) | Err(Error::Tls(::tls::Error::Unsupported))
            ));
        }
    }

    #[test]
    fn preempted_mailbox_does_not_block_capture_or_hide_network_transitions() {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::<[u8; 4], boot::Staged> {
                startup: None,
                update: None,
                microphone_origin: None,
                pending: None,
                returned: None,
                ready_after: None,
                clock: None,
                stream: ServerStats::default(),
                tls: TlsStats::default(),
                progress: Progress::default(),
                worker_now: 0,
            }),
            started: Condvar::new(),
            epoch: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
            failed: AtomicBool::new(false),
        });
        let witness = shared.clone();
        let thread = thread::spawn(move || {
            while !witness.stop.load(Ordering::Acquire) {
                thread::park();
            }
        });
        let mut worker = Worker {
            shared: shared.clone(),
            thread: Some(thread),
            free: None,
            last_now: None,
            epoch: 0,
            stats: Default::default(),
            skipped_busy: 0,
        };
        let held = shared.state.lock().unwrap();
        worker.poll(10, true, None, None).unwrap();
        worker.poll(11, false, None, None).unwrap();
        worker.poll(12, true, None, None).unwrap();
        assert_eq!(shared.epoch.load(Ordering::Acquire), 3);
        assert_eq!(worker.stats().1.skipped_busy, 0);
        drop(held);
        worker.free = Some(Packet {
            bytes: [0; 4],
            frame: None,
            metadata: vec![0; 4].into_boxed_slice(),
            description: None,
            epoch: 0,
        });
        let mut bytes = [0xff, 0xd8, 0xff, 0xd9];
        let mut metadata = *b"data";
        let capture = Capture {
            format: camera::Format {
                width: 1,
                height: 1,
                pixels: camera::PixelFormat::Jpeg,
            },
            len: 4,
            timestamp_ms: 13,
        };
        worker
            .poll(
                13,
                true,
                Some(Frame {
                    sequence: 1,
                    capture,
                    bytes: &bytes,
                }),
                None,
            )
            .unwrap();
        assert!(shared.state.lock().unwrap().pending.is_none());
        shared.state.lock().unwrap().ready_after = Some(0);
        worker
            .poll(
                13,
                true,
                Some(Frame {
                    sequence: 1,
                    capture,
                    bytes: &bytes,
                }),
                Some(Metadata {
                    revision: 7,
                    content_type: "application/test",
                    bytes: &metadata,
                }),
            )
            .unwrap();
        bytes.fill(0);
        metadata.fill(0);
        let packet = shared.state.lock().unwrap().pending.take().unwrap();
        assert_eq!(packet.bytes, [0xff, 0xd8, 0xff, 0xd9]);
        assert_eq!(&*packet.metadata, b"data");
        assert_eq!(packet.description, Some((7, 4, "application/test")));
        assert_eq!(packet.epoch, 3);
        {
            let mut state = shared.state.lock().unwrap();
            state.ready_after = Some(1);
            state.returned = Some(packet);
        }
        worker
            .poll(
                14,
                true,
                Some(Frame {
                    sequence: 1,
                    capture,
                    bytes: &bytes,
                }),
                None,
            )
            .unwrap();
        assert!(shared.state.lock().unwrap().pending.is_none());
        assert!(matches!(
            worker.poll(12, true, None, None),
            Err(Error::Tls(::tls::Error::Time))
        ));
        assert!(worker.stopped());
        worker.stop().unwrap();
        assert!(matches!(
            worker.poll(13, true, None, None),
            Err(Error::Worker)
        ));
    }
}
