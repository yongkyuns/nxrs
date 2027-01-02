//! Paired BLE telemetry sessions stepped by the caller's existing owner.
//! This module has no worker, snapshot subscription or summary cadence. The
//! caller opens one identity lease, chooses UUIDs and offers protocol snapshots.
use super::{
    export::{BatchPlan, Capture, Version, MAX_BYTES, REQUEST_LEN, REQUEST_PREFIX},
    wire, Position, Snapshot,
};
use ::telemetry::publication::Publisher;
use connectivity::ble::{
    listen,
    relay::{self, RelayStream},
    Bearer, BleServices, BleView, Listener, Pairing, PairingError, Wake,
};
use logging::wire::Encoding as LogEncoding;
use maps::wire::{Key, Receiver, Response};
use std::io::{self, Read, Write};
use std::net::SocketAddrV4;
use std::time::{Duration, Instant};

const TIMED_WITH_RELAY: u8 = 4;
const PROTOBUF_WITH_RELAY: u8 = 6;
const PROTOBUF_LOGS: u8 = 7;
const PROTOBUF_LOGS_WITH_RELAY: u8 = 8;
const PRODUCTION: u8 = 9;
const PRODUCTION_WITH_RELAY: u8 = 10;
const PRODUCTION_INTERVAL: Duration = Duration::from_secs(1);
const SYSLOG_REQUEST: u8 = 0x80;
const POSITION_REQUEST_FLAG: u8 = 0x40;
const GNSS_REQUEST_FLAG: u8 = 0x20;
const TEMPERATURE_REQUEST_FLAG: u8 = 0x10;
const REQUEST_FLAGS: u8 =
    SYSLOG_REQUEST | POSITION_REQUEST_FLAG | GNSS_REQUEST_FLAG | TEMPERATURE_REQUEST_FLAG;
const RECORDING_SUMMARY_INTERVAL: Duration = Duration::from_secs(1);
const RECORDING_SUMMARY_MAX_DEFER: Duration = Duration::from_secs(1);
// Single-byte subscription at a legacy input frame boundary. Existing map
// replies begin with NXM5, and older peers never send this tag.
const LEGACY_POSITION_REQUEST: u8 = 0xa7;
const POSITION_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Default)]
struct PositionStream {
    next: Option<Instant>,
    production: bool,
}

impl PositionStream {
    fn enable(&mut self, now: Instant) {
        self.next.get_or_insert(now);
    }

    fn due(&self, now: Instant) -> bool {
        self.next.is_some_and(|next| now >= next)
    }

    fn sent(&mut self, now: Instant) {
        // Preserve the cadence, skipping missed slots instead of queuing a burst.
        self.next = self.next.map(|next| {
            let interval = if self.production {
                PRODUCTION_INTERVAL
            } else {
                POSITION_INTERVAL
            };
            let scheduled = next + interval;
            if scheduled <= now {
                now + interval
            } else {
                scheduled
            }
        });
    }
}

/// Open the selected BLE services. The caller's identity outlives the session.
pub fn pair<'a>(
    identity: &'a tls::Identity,
    services: BleServices,
    product: &'static str,
    wake: Wake,
) -> Result<Output<'a, impl Listener>, PairingError> {
    pair_with_key(identity, services, product, wake, None)
}

/// Like `pair`, optionally use a caller-owned commissioned key for this lease.
/// The second value requests QR presentation after a physical pairing action.
pub fn pair_with_key<'a>(
    identity: &'a tls::Identity,
    services: BleServices,
    product: &'static str,
    wake: Wake,
    key: Option<(&[u8; 32], bool)>,
) -> Result<Output<'a, impl Listener>, PairingError> {
    Output::start_with_key(listen(services, wake)?, identity, product, key)
}

struct Receive<'a, 'tls, T: tls::Stream> {
    connection: &'a mut tls::Connection<'tls, T>,
    defer_empty_input: bool,
}

impl<T: tls::Stream> Read for Receive<'_, '_, T> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if self.defer_empty_input {
            self.connection.read_when_input(output)
        } else {
            self.connection.read(output)
        }
    }
}

/// The real radio's request, batch deadline and partially written bytes.
/// Keeping this state beside Output lets host tests exercise the production
/// encoder and transport boundary with a deterministic nonblocking stream.
struct Export {
    request: [u8; REQUEST_LEN],
    request_len: usize,
    version: Option<Version>,
    syslog: Option<LogEncoding>,
    positions: bool,
    temperatures: bool,
    pending_start: bool,
    bytes: [u8; MAX_BYTES + wire::POSITION_FRAME_BYTES],
    len: usize,
    sent: usize,
    next: Option<Instant>,
    summary_after: Option<Instant>,
    position_stream: PositionStream,
    plan: BatchPlan,
    packet_capacity: Option<usize>,
    next_syslog: Option<Instant>,
}

impl Default for Export {
    fn default() -> Self {
        Self {
            request: [0; REQUEST_LEN],
            request_len: 0,
            version: None,
            syslog: None,
            positions: false,
            temperatures: false,
            pending_start: false,
            bytes: [0; MAX_BYTES + wire::POSITION_FRAME_BYTES],
            len: 0,
            sent: 0,
            next: None,
            summary_after: None,
            position_stream: PositionStream::default(),
            plan: BatchPlan::standard(Version::Fixed),
            packet_capacity: None,
            next_syslog: None,
        }
    }
}

impl Export {
    fn requested(&self) -> bool {
        self.request_len == REQUEST_LEN
    }

    fn relay_requested(&self) -> bool {
        matches!(
            self.request[REQUEST_LEN - 1] & !REQUEST_FLAGS,
            TIMED_WITH_RELAY
                | PROTOBUF_WITH_RELAY
                | PROTOBUF_LOGS_WITH_RELAY
                | PRODUCTION_WITH_RELAY
        )
    }

    fn read_request(&mut self, stream: &mut impl Read, command: Option<u8>) -> io::Result<bool> {
        if self.requested() {
            return Ok(false);
        }
        match stream.read(&mut self.request[self.request_len..]) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => {
                self.request_len += count;
                let prefix_len = self.request_len.min(REQUEST_PREFIX.len());
                if self.request[..prefix_len] != REQUEST_PREFIX[..prefix_len] {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                if self.requested() {
                    // Optional diagnostics and position updates leave the
                    // selected sensor-batch wire version unchanged.
                    let request = self.request[REQUEST_LEN - 1];
                    if command == Some(request) {
                        return Ok(true);
                    }
                    if matches!(request & !REQUEST_FLAGS, PRODUCTION | PRODUCTION_WITH_RELAY) {
                        if request & REQUEST_FLAGS != (SYSLOG_REQUEST | POSITION_REQUEST_FLAG) {
                            return Err(io::ErrorKind::InvalidData.into());
                        }
                        self.syslog = Some(LogEncoding::Protobuf);
                        self.positions = true;
                        self.position_stream.production = true;
                        self.pending_start = true;
                        return Ok(false);
                    }
                    if matches!(
                        request & !REQUEST_FLAGS,
                        PROTOBUF_LOGS | PROTOBUF_LOGS_WITH_RELAY
                    ) && request & SYSLOG_REQUEST == 0
                    {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                    let version = match request & !REQUEST_FLAGS {
                        TIMED_WITH_RELAY => Version::Timed,
                        PROTOBUF_WITH_RELAY | PROTOBUF_LOGS | PROTOBUF_LOGS_WITH_RELAY => {
                            Version::Protobuf
                        }
                        version => {
                            Version::from_request(version).ok_or(io::ErrorKind::InvalidData)?
                        }
                    };
                    self.version = Some(if request & GNSS_REQUEST_FLAG != 0 {
                        if version != Version::Timed {
                            return Err(io::ErrorKind::InvalidData.into());
                        }
                        Version::Gnss
                    } else {
                        version
                    });
                    self.syslog = (request & SYSLOG_REQUEST != 0).then_some(
                        if matches!(
                            request & !REQUEST_FLAGS,
                            PROTOBUF_LOGS | PROTOBUF_LOGS_WITH_RELAY
                        ) {
                            LogEncoding::Protobuf
                        } else {
                            LogEncoding::Json
                        },
                    );
                    self.positions = request & POSITION_REQUEST_FLAG != 0;
                    self.temperatures = request & TEMPERATURE_REQUEST_FLAG != 0;
                    if self.temperatures
                        && !matches!(
                            self.version,
                            Some(Version::Timed | Version::Gnss | Version::Protobuf)
                        )
                    {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                    self.pending_start = true;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error),
        }
        Ok(false)
    }

    fn start(&mut self, capture: &mut Capture, now: Instant) -> io::Result<bool> {
        if self.pending_start && self.position_stream.production {
            self.pending_start = false;
            self.position_stream.enable(now);
            // Production subscriptions never start a raw capture epoch.
            return Ok(false);
        }
        if !self.pending_start
            || !capture
                .enable_version_with_temperatures(self.version.unwrap(), self.temperatures)?
        {
            return Ok(false);
        }
        self.pending_start = false;
        self.plan = self.batch_plan(capture);
        self.next = Some(now + self.plan.interval);
        self.summary_after = Some(now + RECORDING_SUMMARY_INTERVAL);
        if self.positions {
            self.position_stream.enable(now);
        }
        Ok(true)
    }

    fn batch_plan(&self, capture: &Capture) -> BatchPlan {
        capture.batch_plan(
            self.version.unwrap(),
            self.packet_capacity,
            tls::PAIRING_RECORD_OVERHEAD_BYTES,
        )
    }

    fn adapt(&mut self, capture: &Capture, capacity: Option<usize>, now: Instant) {
        if capacity == self.packet_capacity {
            return;
        }
        self.packet_capacity = capacity;
        if let Some(deadline) = self.next {
            self.plan = self.batch_plan(capture);
            self.next = Some(deadline.min(now + self.plan.interval));
        }
    }

    fn batch_ready(&self, capture: &Capture) -> bool {
        capture.ready_slots() >= self.plan.slots
    }

    /// While recording, sensor batches own the stream. Summaries are still
    /// needed for connection state and map requests, so bound ordinary
    /// summary admission to one per second and allow explicit map requests.
    /// After the deferral limit, queue a snapshot even during a partial
    /// export write. The publisher sends it after that frame completes and
    /// before the next sensor batch.
    fn can_offer_summary(&self, capture: &Capture, now: Instant, urgent: bool) -> bool {
        self.next.is_none()
            || urgent
            || self.summary_after.is_none_or(|deadline| {
                now >= deadline
                    && ((self.len == 0 && !self.batch_ready(capture))
                        || now >= deadline + RECORDING_SUMMARY_MAX_DEFER)
            })
    }

    fn summary_accepted(&mut self, now: Instant) {
        if self.next.is_some() {
            self.summary_after = Some(now + RECORDING_SUMMARY_INTERVAL);
        }
    }

    /// True means a suffix remains. A completed write releases the frame so
    /// the consumer can use the same turn for the next batch.
    fn write_pending(&mut self, stream: &mut impl Write) -> io::Result<bool> {
        if self.len == 0 {
            return Ok(false);
        }
        match stream.write(&self.bytes[self.sent..self.len]) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(count) => self.sent += count,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error),
        }
        if self.sent == self.len {
            self.sent = 0;
            self.len = 0;
        }
        Ok(self.len != 0)
    }

    fn service(
        &mut self,
        capture: &mut Capture,
        stream: &mut impl Write,
        now: Instant,
        position: impl FnOnce() -> Option<Position>,
    ) -> io::Result<()> {
        if self.write_pending(stream)? {
            return Ok(());
        }
        if self.position_stream.production {
            if self.position_stream.due(now) {
                let frame = wire::binary_position_frame(position());
                self.bytes[..frame.len()].copy_from_slice(&frame);
                self.len = frame.len();
                self.position_stream.sent(now);
                self.write_pending(stream)?;
            }
            return Ok(());
        }
        let Some(deadline) = self.next else {
            return Ok(());
        };
        let version = self.version.unwrap();
        let mut plan = self.plan;
        if plan.bytes < MAX_BYTES {
            let standard = BatchPlan::standard(version);
            if capture.ready_slots() >= standard.slots {
                // After a stall, amortize headers over the original full batch
                // to drain the pool at the highest available byte efficiency.
                plan = standard;
            } else if self.position_stream.due(now) {
                plan.bytes = plan.bytes.saturating_sub(wire::POSITION_FRAME_BYTES);
            }
        }
        let sensor_bytes = (&mut self.bytes[..MAX_BYTES]).try_into().unwrap();
        if let Some(batch) = capture.take_bounded(sensor_bytes, now >= deadline, version, plan)? {
            self.len = batch.len;
            self.next = (!batch.terminal).then(|| now + self.plan.delay(capture.ready_slots()));
            if batch.terminal {
                // The terminal key is now owned by this immutable wire frame.
                // Pool retirement does not destroy it during partial writes.
                capture.finish();
            } else if self.position_stream.due(now) {
                // Coalesce navigation with an already admitted sensor batch.
                // Never wait, reserve another queue slot, or sample while
                // the previous immutable suffix is still being written.
                let frame = wire::binary_position_frame(position());
                self.bytes[self.len..self.len + frame.len()].copy_from_slice(&frame);
                self.len += frame.len();
                self.position_stream.sent(now);
            }
            self.write_pending(stream)?;
        }
        Ok(())
    }
}

/// Synchronous paired telemetry/export protocol over an injected BLE listener.
/// `service` advances bounded transport/export work; `offer` supplies summaries.
/// Keep the identity and capture owner alive until this value is dropped.
/// The caller owns summary cadence, waiting and session expiry. Finish any
/// active capture when cancelling or dropping the session; dropping this value
/// releases its connection and listener without retaining the capture owner.
pub struct Output<'a, L: Listener> {
    pairing: Pairing<'a, L>,
    product: &'static str,
    tile: Receiver,
    relay: relay::Relay,
    advertised_tile: Option<Key>,
    export: Export,
    last_export_service: Option<Instant>,
    max_service_gap: Duration,
    publication: Publisher<Snapshot, wire::Frame<768>>,
    drained: bool,
}

impl<'a, L: Listener> Output<'a, L> {
    /// Use an existing listener without opening a modem or spawning a worker.
    pub fn start(
        listener: L,
        identity: &'a tls::Identity,
        product: &'static str,
    ) -> Result<Self, PairingError> {
        Self::start_with_key(listener, identity, product, None)
    }

    /// Start the authenticated tracker output using an existing commissioned pairing key.
    pub fn start_with_key(
        listener: L,
        identity: &'a tls::Identity,
        product: &'static str,
        key: Option<(&[u8; 32], bool)>,
    ) -> Result<Self, PairingError> {
        let expires = Instant::now() + Duration::from_secs(3600);
        let pairing = match key {
            Some((key, reveal)) => Pairing::with_key(listener, identity, key, expires, reveal)?,
            None => Pairing::new(listener, identity, expires)?,
        };
        Ok(Self {
            pairing,
            product,
            tile: Receiver::default(),
            relay: relay::Relay::default(),
            advertised_tile: None,
            export: Export::default(),
            last_export_service: None,
            max_service_gap: Duration::ZERO,
            publication: Publisher::default(),
            drained: false,
        })
    }
    /// Retire the BLE resource before a caller enters hardware maintenance.
    pub fn shutdown(&mut self, deadline: Instant) -> Result<(), PairingError> {
        self.pairing.shutdown(deadline).map_err(PairingError::Ble)
    }

    /// Whether the native BLE listener has an active admission lease.
    pub fn is_listening(&self) -> bool {
        self.pairing.is_listening()
    }

    /// Current BLE pairing/connection state for presentation. A disconnected
    /// previously paired session remains Paired and can accept another peer.
    pub fn view(&self) -> BleView {
        self.pairing.view()
    }
    /// Whether the current peer has completed the TLS handshake.
    pub fn live(&self) -> bool {
        self.pairing.live()
    }

    /// An authenticated recording has a partially sent frame or a complete
    /// sensor batch ready. Defer new background radio work until it drains.
    pub fn export_backlogged(&self, capture: &Capture) -> bool {
        self.pairing.live()
            && (self.export.len != 0
                || (self.export.next.is_some() && self.export.batch_ready(capture)))
    }

    /// Current authenticated BLE connection lifetime; absent when the
    /// temporary pairing grant expires or the connection retires.
    pub fn authenticated_peer(&self) -> Option<std::num::NonZeroU32> {
        self.pairing.authenticated_peer()
    }

    /// An authenticated export peer has enabled the relay protocol.
    pub fn relay_ready(&self) -> bool {
        self.pairing.live() && self.export.relay_requested()
    }

    /// Open a relay stream to the supplied IPv4 address through the paired peer.
    pub fn open_relay(&mut self, address: SocketAddrV4) -> io::Result<RelayStream> {
        if !self.relay_ready() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        self.relay.open(address)
    }

    /// Whether the authenticated peer currently admits another relay connection.
    pub fn relay_available(&self) -> bool {
        self.relay_ready() && self.relay.has_slot()
    }

    /// Show the existing pairing code again when no authenticated peer is live.
    /// This neither replaces the identity nor extends the session lifetime.
    pub fn show_pairing_code(&mut self) {
        self.pairing.show_pairing_code();
    }

    /// Whether the one-hour session lifetime has elapsed. The caller retires
    /// this output and finishes capture before opening a replacement session.
    pub fn expire(&mut self, now: Instant) -> bool {
        if self.pairing.expire(now) {
            self.relay.reset();
            true
        } else {
            false
        }
    }

    /// Whether an accepted transport needs polling, including TLS negotiation.
    pub fn active(&self) -> bool {
        self.pairing.active()
    }

    /// Combine protocol/idle retry deadlines with the caller's next active
    /// transport poll, `active_at`. Readiness hints may require an earlier turn.
    /// This excludes summary cadence; the caller combines that deadline too.
    pub fn next_service(&self, now: Instant, active_at: Instant) -> Instant {
        let mut wake = if self.active() {
            active_at
        } else {
            self.pairing
                .idle_retry_at()
                .unwrap_or(self.pairing.expires())
        };
        // A short batch wakes at its deadline, independent of the transport's
        // polling phase. An expired empty deadline must not cause a busy loop;
        // the next publication hint or active poll will recheck it.
        if self.export.len == 0 {
            if let Some(deadline) = self.export.next.filter(|deadline| *deadline > now) {
                wake = wake.min(deadline);
            }
        }
        if !self.pairing.notifying() || self.export.position_stream.production {
            if let Some(deadline) = self
                .export
                .position_stream
                .next
                .filter(|&deadline| deadline > now)
            {
                wake = wake.min(deadline);
            }
        }
        wake.min(self.pairing.expires())
    }

    /// Like `next_service`, with readiness-driven waits while exporting or
    /// waiting for the first export request on an authenticated connection.
    /// The owner services readiness promptly and reschedules newly queued work.
    /// Use `next_service` when awaiting a map response.
    pub fn next_recording_service(&self, now: Instant, poll: Instant) -> Instant {
        if self.pairing.live()
            && self.pairing.notifying()
            && self.export.len == 0
            && !self.export.position_stream.production
            && self.publication.is_idle()
            && self.relay.has_slot()
            && !self.relay.pending_read()
            && self.tile.at_response_boundary()
        {
            let deadline = self.export.next.or_else(|| {
                self.pairing
                    .connection()
                    .filter(|_| !self.export.requested())
                    .and_then(tls::Connection::read_wait_until)
            });
            // An overdue batch, a blocked retransmission, and ongoing TLS
            // work keep a bounded retry.
            if let Some(deadline) = deadline.filter(|&at| at > now) {
                let wake = self
                    .pairing
                    .notification_retry_at(poll)
                    .map_or(deadline, |retry| {
                        deadline.min(if retry > now { retry } else { poll })
                    });
                return wake.min(self.pairing.expires());
            }
        }
        self.next_service(now, poll)
    }

    /// Consume the listener's retained readiness hint. Capture publications
    /// have their own hint; the caller checks both before its logical wait.
    pub fn take_ready(&self) -> bool {
        self.pairing.take_ready()
    }

    /// Advance bounded BLE, capture-export and optional phone-tile work.
    /// `wanted` is the current phone tile request; None disables that exchange.
    /// Completed tile responses return to the caller, which owns route selection.
    ///
    /// Pending export bytes take priority. Otherwise a queued summary uses the
    /// turn before a new export batch or tile read. Leave service turns without
    /// a queued summary so those exchanges can progress; offering a new summary
    /// after every turn can starve them.
    ///
    /// A transport/protocol error is logged and retires the current connection,
    /// queued frames and capture epoch. The listener remains available to accept
    /// another peer, and [`Self::view`] reflects the disconnected state. The
    /// caller continues capture retirement and decides when to end this session.
    pub fn service(
        &mut self,
        capture: &mut Capture,
        now: Instant,
        wanted: Option<Key>,
    ) -> Option<Response> {
        self.service_with_position(capture, now, wanted, || None)
    }

    /// Like [Self::service], with a caller-supplied qualified position.
    /// Read the position only when admitting a summary or negotiated update.
    /// A waiting frame never retains an extra position queue.
    // Keep per-turn protocol scratch out of the caller's retained frame; the
    // caller can perform another TLS handshake between BLE service turns.
    #[inline(never)]
    pub fn service_with_position(
        &mut self,
        capture: &mut Capture,
        now: Instant,
        wanted: Option<Key>,
        position: impl FnMut() -> Option<Position>,
    ) -> Option<Response> {
        self.service_with_command(capture, now, wanted, position, None, |_, _, _| {
            Err(io::ErrorKind::Unsupported.into())
        })
    }

    /// Admit an application-selected initial command on a new authenticated
    /// notification stream. It runs exclusively before sensor export starts.
    /// The command owner supplies the blocking/deadline policy and the stream
    /// is retired when it returns. Other request versions remain unchanged.
    #[inline(never)]
    pub fn service_with_command(
        &mut self,
        capture: &mut Capture,
        now: Instant,
        wanted: Option<Key>,
        position: impl FnMut() -> Option<Position>,
        command: Option<u8>,
        handle: impl FnOnce(
            &mut tls::Connection<'a, Bearer<L::Transport>>,
            Instant,
            &mut dyn FnMut() -> io::Result<()>,
        ) -> io::Result<()>,
    ) -> Option<Response> {
        self.tile.retain(wanted);
        if let Some(last) = self.last_export_service.as_mut() {
            self.max_service_gap = self.max_service_gap.max(now.duration_since(*last));
            *last = now;
        }
        let error = match self.poll(capture, now, wanted, position, command, handle) {
            Ok(response) if !self.pairing.expire(Instant::now().max(now)) => return response,
            Ok(_) => io::ErrorKind::TimedOut.into(),
            Err(error) => error,
        };
        log::warn!("{} BLE session ended: {error}", self.product);
        self.retire_peer(capture);
        None
    }

    fn retire_peer(&mut self, capture: &mut Capture) {
        self.pairing.retire();
        let high_water = capture.finish();
        if self.last_export_service.take().is_some() {
            log::info!(
                "{} BLE export: high_water={high_water} samples max_service_gap={} us capacity={} samples",
                self.product,
                self.max_service_gap.as_micros(),
                capture.capacity(),
            );
        }
        self.tile = Receiver::default();
        self.relay.reset();
        self.advertised_tile = None;
        self.export = Export::default();
        self.drained = false;
        self.publication = Publisher::default();
    }

    fn poll(
        &mut self,
        capture: &mut Capture,
        now: Instant,
        wanted: Option<Key>,
        mut position: impl FnMut() -> Option<Position>,
        command: Option<u8>,
        handle: impl FnOnce(
            &mut tls::Connection<'a, Bearer<L::Transport>>,
            Instant,
            &mut dyn FnMut() -> io::Result<()>,
        ) -> io::Result<()>,
    ) -> io::Result<Option<Response>> {
        let mut response = None;
        self.pairing.poll(now)?;
        let notifications = self.pairing.notifying();
        self.export
            .adapt(capture, self.pairing.notification_payload_capacity(), now);
        let expires = self.pairing.expires();
        if let Some((conn, listener)) = self.pairing.connection_and_listener_mut() {
            // A new peer can select production diagnostics even when a
            // development capture source has failed. Stop raw export as soon
            // as its request has been admitted, before sending further data.
            if notifications
                && !self.export.requested()
                && self.publication.is_idle()
                && self.export.read_request(
                    &mut Receive {
                        connection: conn,
                        defer_empty_input: true,
                    },
                    command,
                )?
            {
                handle(conn, expires, &mut || {
                    listener.take_ready();
                    listener.service()
                })?;
                self.retire_peer(capture);
                return Ok(None);
            }
            if notifications
                && self.export.requested()
                && !self.export.position_stream.production
                && capture.failed()
            {
                return Err(io::ErrorKind::NotConnected.into());
            }
            if notifications && self.export.start(capture, now)? {
                self.last_export_service = Some(now);
                self.max_service_gap = Duration::ZERO;
            }
            if (self.relay.writing() && self.relay.send(conn)?)
                || self.export.write_pending(conn)?
            {
                return Ok(None);
            }
            let tile_ready = !notifications || self.export.requested();
            let requested_tile = wanted.filter(|_| tile_ready);
            if !self.publication.is_idle() {
                self.drained = if notifications {
                    self.publication.enqueue(conn, now, expires, |snapshot| {
                        let frame = wire::export_frame_with_relay(
                            snapshot,
                            capture.scales(),
                            requested_tile,
                            if self.export.positions {
                                None
                            } else {
                                position()
                            },
                            !self.export.requested(),
                        )?;
                        self.advertised_tile = requested_tile;
                        Ok(wire::Frame::Text(frame))
                    })?
                } else {
                    self.publication.service(conn, now, expires, |snapshot| {
                        let frame = wire::ble_frame_with_position(
                            snapshot,
                            requested_tile,
                            position(),
                            true,
                        )?;
                        self.advertised_tile = requested_tile;
                        Ok(wire::Frame::Text(frame))
                    })?
                };
                if !notifications || !self.publication.is_idle() {
                    return Ok(None);
                }
            }
            if !notifications {
                self.drained = match conn.flush() {
                    Ok(()) => true,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => false,
                    Err(error) => return Err(error),
                };
            }
            // Read a bounded portion per turn, then service the sensor batch.
            if tile_ready && (notifications || self.drained) {
                let mut input = Receive {
                    connection: conn,
                    defer_empty_input: notifications
                        && wanted.is_none()
                        && self.tile.at_response_boundary()
                        && self.relay.has_slot()
                        && !self.relay.pending_read(),
                };
                response = if self.export.relay_requested() {
                    receive_phone(&mut input, &mut self.tile, &mut self.relay, wanted)?
                } else if notifications {
                    self.tile.poll(&mut input, wanted)?
                } else {
                    receive_legacy(
                        &mut input,
                        &mut self.tile,
                        &mut self.export.position_stream,
                        wanted,
                        now,
                    )?
                };
            }
            // Share the existing publisher with the low-rate full dashboard.
            // A tile read always gets its turn before admitting a position frame.
            if !notifications
                && self.drained
                && self.export.position_stream.due(now)
                && self
                    .publication
                    .try_frame(expires.min(now + Duration::from_secs(1)), || {
                        Ok(Some(wire::Frame::Text(wire::position_frame(position())?)))
                    })?
            {
                self.export.position_stream.sent(now);
            }
            if notifications && !self.relay.send(conn)? {
                self.export.service(capture, conn, now, position)?;
            }
        }
        Ok(response)
    }

    /// Whether the current phone request still needs a summary advertisement.
    /// This is protocol state; the caller decides whether to send it immediately.
    pub fn needs_tile_advertisement(&self, wanted: Option<Key>) -> bool {
        wanted.is_some()
            && wanted != self.advertised_tile
            && (!self.pairing.notifying() || self.export.requested())
    }

    /// Sample and queue one summary if the stream can accept it. The producer
    /// is called only after admission. The caller advances its cadence when
    /// this returns true. During recording, ordinary summaries are admitted
    /// at most once per second and defer to complete sensor batches for at most
    /// one further second. An overdue summary can wait in the publisher
    /// while an export frame finishes; it is sent before the next batch.
    /// Pending frame bytes are never replaced, including during export.
    /// Choose a cadence that leaves service turns without queued summaries for
    /// export and tile progress; see [`Self::service`] for their priority.
    pub fn offer(
        &mut self,
        capture: &Capture,
        now: Instant,
        urgent: bool,
        snapshot: impl FnOnce() -> Snapshot,
    ) -> bool {
        if self.pairing.live()
            && (self.drained || self.pairing.notifying())
            && self.publication.is_idle()
            && self.export.can_offer_summary(capture, now, urgent)
        {
            self.publication.offer(snapshot());
            self.export.summary_accepted(now);
            true
        } else {
            false
        }
    }

    /// Admit one best-effort diagnostic chunk between summary/export frames.
    /// Only an authenticated notification peer that requested the syslog flag
    /// receives these records. Legacy requests and polling peers are unchanged.
    /// The caller offers due summaries first and owns the log rate allowance.
    /// No read occurs while another frame or a complete sensor batch is pending;
    /// a partial syslog frame
    /// retains its bytes and has a three-second deadline on the current stream.
    pub fn offer_syslog(
        &mut self,
        capture: &Capture,
        now: Instant,
        sequence: u64,
        read: impl FnOnce(&mut [u8]) -> io::Result<usize>,
    ) -> io::Result<bool> {
        let Some(encoding) = self.export.syslog else {
            return Ok(false);
        };
        if !self.pairing.live()
            || !self.pairing.notifying()
            || self.export.len != 0
            || self.export.batch_ready(capture)
            || self.export.next_syslog.is_some_and(|next| now < next)
        {
            return Ok(false);
        }
        let admitted =
            self.publication
                .try_frame(now + Duration::from_secs(3), || match encoding {
                    LogEncoding::Json => logging::wire::syslog_frame(sequence, read)
                        .map(|frame| frame.map(wire::Frame::Text)),
                    LogEncoding::Protobuf => logging::wire::protobuf_frame(sequence, read)
                        .map(|frame| frame.map(wire::Frame::Binary)),
                })?;
        if admitted && self.export.position_stream.production {
            self.export.next_syslog = Some(now + PRODUCTION_INTERVAL);
        }
        Ok(admitted)
    }
}
fn receive_legacy(
    connection: &mut impl Read,
    tile: &mut Receiver,
    stream: &mut PositionStream,
    wanted: Option<Key>,
    now: Instant,
) -> io::Result<Option<Response>> {
    if !tile.at_response_boundary() {
        return tile.poll(connection, wanted);
    }
    let Some(tag) = relay::read_tag(connection)? else {
        return Ok(None);
    };
    if tag == LEGACY_POSITION_REQUEST {
        stream.enable(now);
        Ok(None)
    } else {
        tile.poll(&mut io::Cursor::new([tag]).chain(connection), wanted)
    }
}

fn receive_phone(
    connection: &mut impl Read,
    tile: &mut Receiver,
    relay: &mut relay::Relay,
    wanted: Option<Key>,
) -> io::Result<Option<Response>> {
    if relay.pending_read() {
        relay.receive(connection)?;
    } else if !tile.at_response_boundary() {
        return tile.poll(connection, wanted);
    } else {
        if let Some(tag) = relay::read_tag(connection)? {
            if tag == relay::TAG {
                relay.begin_read()?;
            } else {
                return tile.poll(&mut io::Cursor::new([tag]).chain(connection), wanted);
            }
        }
    }
    Ok(None)
}

impl<L: Listener> Drop for Output<'_, L> {
    fn drop(&mut self) {
        self.relay.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::super::export::tests::{decode, fix, fixture, imu, pause_record};
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn product_command_is_admitted_only_on_the_selected_initial_request() {
        let mut export = Export::default();
        assert!(!export.read_request(&mut b"NX".as_slice(), Some(9)).unwrap());
        assert!(export
            .read_request(&mut b"RS\x09".as_slice(), Some(9))
            .unwrap());
        assert!(export.version.is_none());
        assert!(!export.pending_start);
        let mut legacy = Export::default();
        assert!(legacy
            .read_request(&mut b"NXRS\x09".as_slice(), None)
            .is_err());
    }

    #[test]
    fn temperature_negotiation_requires_timed_export() {
        for request in [3, 4, 5, 6] {
            let mut export = Export::default();
            let mut bytes = *b"NXRS\0";
            bytes[4] = request | TEMPERATURE_REQUEST_FLAG;
            export.read_request(&mut bytes.as_slice(), None).unwrap();
            assert!(export.temperatures);
            assert_eq!(
                export.version,
                Some(if request < 5 {
                    Version::Timed
                } else {
                    Version::Protobuf
                })
            );
        }
        for request in [1, 2] {
            let mut export = Export::default();
            let mut bytes = *b"NXRS\0";
            bytes[4] = request | TEMPERATURE_REQUEST_FLAG;
            assert_eq!(
                export
                    .read_request(&mut bytes.as_slice(), None)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
        }
    }

    #[test]
    fn syslog_opt_in_preserves_all_legacy_sensor_versions() {
        for (request, version) in [
            (1, Version::Fixed),
            (2, Version::Compact),
            (3, Version::Timed),
            (4, Version::Timed),
            (5, Version::Protobuf),
            (6, Version::Protobuf),
        ] {
            for opt_in in [false, true] {
                let mut export = Export::default();
                let mut bytes = *b"NXRS\0";
                bytes[4] = request | if opt_in { SYSLOG_REQUEST } else { 0 };
                let mut source = bytes.as_slice();
                export.read_request(&mut source, None).unwrap();
                assert_eq!(export.version, Some(version));
                assert_eq!(export.syslog, opt_in.then_some(LogEncoding::Json));
                assert_eq!(
                    export.relay_requested(),
                    matches!(request, TIMED_WITH_RELAY | PROTOBUF_WITH_RELAY)
                );
                // Sensor framing remains the original version number.
                assert_eq!(export.version.unwrap() as u8, version as u8);
            }
        }
        for version in [0, 7, 8, 0x80, 0xff] {
            let mut export = Export::default();
            let mut bytes = *b"NXRS\0";
            bytes[4] = version;
            assert_eq!(
                export
                    .read_request(&mut bytes.as_slice(), None)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
        }
    }

    #[test]
    fn protobuf_log_request_keeps_sensor_version_and_relay_selection() {
        for base in [PROTOBUF_LOGS, PROTOBUF_LOGS_WITH_RELAY] {
            let mut export = Export::default();
            let request = [
                b'N',
                b'X',
                b'R',
                b'S',
                base | SYSLOG_REQUEST | POSITION_REQUEST_FLAG | TEMPERATURE_REQUEST_FLAG,
            ];
            export.read_request(&mut request.as_slice(), None).unwrap();
            assert_eq!(export.version, Some(Version::Protobuf));
            assert_eq!(export.syslog, Some(LogEncoding::Protobuf));
            assert_eq!(export.relay_requested(), base == PROTOBUF_LOGS_WITH_RELAY);
            assert!(export.positions && export.temperatures);
        }
    }

    #[test]
    fn gnss_extension_negotiates_independently_of_other_flags() {
        for request in [0x23, 0xe4, 0x33, 0xf4] {
            let mut export = Export::default();
            let mut bytes = *b"NXRS\0";
            bytes[4] = request;
            export.read_request(&mut bytes.as_slice(), None).unwrap();
            assert_eq!(export.version, Some(Version::Gnss));
            assert_eq!(export.relay_requested(), request & !REQUEST_FLAGS == 4);
            assert_eq!(
                export.syslog,
                (request & SYSLOG_REQUEST != 0).then_some(LogEncoding::Json)
            );
            assert_eq!(export.positions, request & POSITION_REQUEST_FLAG != 0);
            assert_eq!(export.temperatures, request & TEMPERATURE_REQUEST_FLAG != 0);
        }
        let mut export = Export::default();
        assert_eq!(
            export
                .read_request(&mut b"NXRS\x21".as_slice(), None)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn position_subscription_preserves_tile_framing_and_skips_missed_slots() {
        let now = Instant::now();
        let mut stream = PositionStream::default();
        assert!(!stream.due(now));
        let key = Key {
            zoom: maps::Zoom::default(),
            x: 1,
            y: 2,
        };
        let input = [&[LEGACY_POSITION_REQUEST][..], &key.request(), &[1]].concat();
        let mut input = input.as_slice();
        let mut tile = Receiver::default();
        assert!(
            receive_legacy(&mut input, &mut tile, &mut stream, Some(key), now)
                .unwrap()
                .is_none()
        );
        assert!(stream.due(now));
        stream.sent(now);
        assert!(!stream.due(now + Duration::from_millis(99)));
        assert!(stream.due(now + Duration::from_millis(100)));
        let late = now + Duration::from_secs(1);
        stream.sent(late);
        assert!(!stream.due(late));
        assert!(stream.due(late + POSITION_INTERVAL));
        let mut found = false;
        while !input.is_empty() {
            if let Some(Response::Unavailable(actual)) =
                receive_legacy(&mut input, &mut tile, &mut stream, Some(key), now).unwrap()
            {
                assert_eq!(actual, key);
                found = true;
            }
        }
        assert!(found);
    }

    #[test]
    fn phone_reader_preserves_tile_framing_between_relay_frames() {
        let address = "192.0.2.2:8444".parse().unwrap();
        let mut relay = relay::Relay::default();
        let mut tunnel = relay.open(address).unwrap();
        relay.send(&mut Vec::new()).unwrap();
        let wanted = Key {
            zoom: maps::Zoom::default(),
            x: 1,
            y: 2,
        };
        let input = [
            &[0xa6, 2, 0, 0, 0, 1, 0, 2, 50, 51][..],
            &wanted.request(),
            &[1],
            &[0xa6, 3, 0, 0, 0, 1, 0, 0],
        ]
        .concat();
        let mut input = input.as_slice();
        let mut tile = Receiver::default();
        let mut found = false;
        while !input.is_empty() {
            if let Some(Response::Unavailable(key)) =
                receive_phone(&mut input, &mut tile, &mut relay, Some(wanted)).unwrap()
            {
                assert_eq!(key, wanted);
                found = true;
            }
        }
        let mut bytes = Vec::new();
        tunnel.read_to_end(&mut bytes).unwrap();
        assert!(found);
        assert_eq!(bytes, [50, 51]);
    }

    enum WriteStep {
        Limit(usize),
        Block,
        Zero,
        Fail,
    }

    struct Peer {
        incoming: VecDeque<u8>,
        output: Vec<u8>,
        steps: VecDeque<WriteStep>,
    }

    impl Peer {
        fn request(version: Version) -> Self {
            Self {
                incoming: [b'N', b'X', b'R', b'S', version as u8].into(),
                output: Vec::new(),
                steps: VecDeque::new(),
            }
        }
    }

    impl Read for Peer {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            let byte = self.incoming.pop_front().ok_or(io::ErrorKind::WouldBlock)?;
            bytes[0] = byte;
            Ok(1)
        }
    }

    impl Write for Peer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let count = match self.steps.pop_front() {
                Some(WriteStep::Block) => return Err(io::ErrorKind::WouldBlock.into()),
                Some(WriteStep::Zero) => return Ok(0),
                Some(WriteStep::Fail) => return Err(io::ErrorKind::BrokenPipe.into()),
                Some(WriteStep::Limit(count)) => count.min(bytes.len()),
                None => bytes.len(),
            };
            self.output.extend_from_slice(&bytes[..count]);
            Ok(count)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn request(export: &mut Export, peer: &mut Peer) {
        for _ in 0..REQUEST_LEN {
            export.read_request(peer, None).unwrap();
        }
        assert!(export.requested());
    }

    fn frames(bytes: &[u8]) -> Vec<&[u8]> {
        let mut frames = Vec::new();
        let mut offset = 0;
        while offset < bytes.len() {
            let end = offset
                + 4
                + usize::from(u16::from_le_bytes(
                    bytes[offset + 2..offset + 4].try_into().unwrap(),
                ));
            frames.push(&bytes[offset..end]);
            offset = end;
        }
        frames
    }

    #[test]
    fn capacity_change_preserves_pending_frame() {
        let scale = [0.125_f32.to_bits(), 0.25_f32.to_bits()];
        let (mut capture, [mut primary, _, _gnss]) = fixture([Some(scale); 2]);
        let now = Instant::now();
        let mut export = Export::default();
        let mut peer = Peer::request(Version::Timed);
        request(&mut export, &mut peer);
        export.adapt(&capture, Some(240), now);
        assert!(export.start(&mut capture, now).unwrap());
        for sequence in 0..12 {
            primary.record(imu(0, sequence, sequence * 10));
        }
        peer.steps.push_back(WriteStep::Limit(3));
        export
            .service(&mut capture, &mut peer, now, || None)
            .unwrap();
        assert_eq!(export.sent, 3);
        let expected = export.bytes[..export.len].to_vec();
        export.adapt(&capture, Some(120), now);
        assert_eq!(&export.bytes[..export.len], expected);
        assert_eq!(export.sent, 3);
        export
            .service(&mut capture, &mut peer, now, || None)
            .unwrap();
        assert_eq!(peer.output, expected);
        assert_eq!(export.len, 0);
    }

    #[test]
    fn packet_budget_reserves_due_position_and_drains_full_backlog() {
        let scale = [0.125_f32.to_bits(), 0.25_f32.to_bits()];
        let scales = [Some(scale); 2];
        let (mut capture, [mut primary, mut secondary, _gnss]) = fixture(scales);
        let now = Instant::now();
        let mut export = Export::default();
        let mut peer = Peer::request(Version::Timed);
        *peer.incoming.back_mut().unwrap() |= POSITION_REQUEST_FLAG;
        request(&mut export, &mut peer);
        export.adapt(&capture, Some(240), now);
        assert!(export.start(&mut capture, now).unwrap());
        for sequence in 0..6 {
            primary.record(imu(0, sequence, sequence * 10));
            secondary.record(imu(1, sequence, sequence * 10));
        }
        export
            .service(&mut capture, &mut peer, now, || None)
            .unwrap();
        let end = peer.output.len() - wire::POSITION_FRAME_BYTES;
        assert_eq!(peer.output[end], 0xa7);
        assert!(peer.output.len() + tls::PAIRING_RECORD_OVERHEAD_BYTES <= 240);
        assert_eq!(decode(&peer.output[..end], scales).len(), 10);
        assert_eq!(capture.ready_slots(), 2);
        peer.output.clear();
        // A complete standard batch is now waiting after a transport stall.
        for sequence in 6..13 {
            primary.record(imu(0, sequence, sequence * 10));
            secondary.record(imu(1, sequence, sequence * 10));
        }
        export
            .service(
                &mut capture,
                &mut peer,
                now + Duration::from_millis(75),
                || None,
            )
            .unwrap();
        assert_eq!(decode(&peer.output, scales).len(), 16);
        assert_eq!(capture.ready_slots(), 0);
    }

    #[test]
    fn full_backlog_retains_an_active_service_deadline() {
        let (mut capture, [_, _, mut gnss]) = fixture([None; 2]);
        let now = Instant::now();
        let mut export = Export::default();
        let mut peer = Peer::request(Version::Timed);
        request(&mut export, &mut peer);
        assert!(export.start(&mut capture, now).unwrap());

        // A short transport stall can leave several complete batches queued.
        // The consumer's next turn must remain the active transport poll,
        // rather than imposing a fresh 75 ms short-batch delay each time.
        for sequence in 0..48 {
            gnss.record(fix(sequence));
        }
        let resumed = now + Duration::from_millis(240);
        export
            .service(&mut capture, &mut peer, resumed, || None)
            .unwrap();
        assert_eq!(frames(&peer.output).len(), 1);
        assert_eq!(export.next, Some(resumed));

        let active_poll = resumed + Duration::from_millis(15);
        export
            .service(&mut capture, &mut peer, active_poll, || None)
            .unwrap();
        assert_eq!(frames(&peer.output).len(), 2);
        assert_eq!(export.next, Some(active_poll));

        let complete = active_poll + Duration::from_millis(15);
        export
            .service(&mut capture, &mut peer, complete, || None)
            .unwrap();
        assert_eq!(frames(&peer.output).len(), 3);
        assert_eq!(
            export.next,
            Some(complete + Version::Timed.batch_interval())
        );
    }

    #[test]
    fn negotiated_positions_share_sensor_batches_and_respect_partial_writes() {
        let (mut capture, [_, _, mut gnss]) = fixture([None; 2]);
        let now = Instant::now();
        let mut export = Export::default();
        let mut peer = Peer::request(Version::Timed);
        *peer.incoming.back_mut().unwrap() |= POSITION_REQUEST_FLAG;
        request(&mut export, &mut peer);
        assert!(export.positions);
        assert!(export.start(&mut capture, now).unwrap());
        for sequence in 0..16 {
            gnss.record(fix(sequence));
        }
        let estimate = Position {
            timestamp_us: 123456,
            latitude_deg: 45.25,
            longitude_deg: -76.5,
            imu: 1,
            heading_deg: Some(270),
        };
        peer.steps.push_back(WriteStep::Limit(3));
        export
            .service(&mut capture, &mut peer, now, || Some(estimate))
            .unwrap();
        peer.steps.push_back(WriteStep::Block);
        export
            .service(&mut capture, &mut peer, now, || {
                panic!("partial write sampled again")
            })
            .unwrap();
        export
            .service(&mut capture, &mut peer, now, || {
                panic!("empty batch sampled")
            })
            .unwrap();
        let first = peer.output.len() - wire::POSITION_FRAME_BYTES;
        assert_eq!(decode(&peer.output[..first], [None; 2]).len(), 16);
        assert_eq!(
            &peer.output[first..],
            &wire::binary_position_frame(Some(estimate))
        );
        assert_eq!(peer.output[first], 0xa7);
        assert_eq!(peer.output[first + 2], 1);
        assert_eq!(
            u64::from_le_bytes(peer.output[first + 3..first + 11].try_into().unwrap()),
            123456
        );

        let before = peer.output.len();
        for sequence in 16..32 {
            gnss.record(fix(sequence));
        }
        export
            .service(
                &mut capture,
                &mut peer,
                now + Duration::from_millis(75),
                || panic!("position sampled early"),
            )
            .unwrap();
        assert_eq!(decode(&peer.output[before..], [None; 2]).len(), 16);

        let before = peer.output.len();
        for sequence in 32..48 {
            gnss.record(fix(sequence));
        }
        export
            .service(
                &mut capture,
                &mut peer,
                now + Duration::from_millis(150),
                || None,
            )
            .unwrap();
        let end = peer.output.len() - wire::POSITION_FRAME_BYTES;
        assert_eq!(decode(&peer.output[before..end], [None; 2]).len(), 16);
        assert_eq!(&peer.output[end..], &wire::binary_position_frame(None));
        assert_eq!(
            export.position_stream.next,
            Some(now + Duration::from_millis(200))
        );
    }

    #[test]
    fn production_subscription_sends_position_once_per_second_without_capture() {
        let (mut capture, [_, _, mut gnss]) = fixture([None; 2]);
        let now = Instant::now();
        let mut export = Export::default();
        export
            .read_request(&mut b"NXRS\xca".as_slice(), None)
            .unwrap();
        assert!(export.relay_requested());
        assert_eq!(export.syslog, Some(LogEncoding::Protobuf));
        assert!(!export.start(&mut capture, now).unwrap());
        assert!(export.next.is_none());
        assert!(export.position_stream.production);
        let mut output = Vec::new();
        export
            .service(&mut capture, &mut output, now, || None)
            .unwrap();
        assert_eq!(output, wire::binary_position_frame(None));
        gnss.record(fix(1));
        assert_eq!(capture.ready_slots(), 0);
        export
            .service(
                &mut capture,
                &mut output,
                now + Duration::from_millis(999),
                || panic!("early position"),
            )
            .unwrap();
        assert_eq!(output.len(), wire::POSITION_FRAME_BYTES);
        export
            .service(
                &mut capture,
                &mut output,
                now + Duration::from_secs(1),
                || None,
            )
            .unwrap();
        assert_eq!(output.len(), 2 * wire::POSITION_FRAME_BYTES);
        assert_eq!(
            export.position_stream.next,
            Some(now + Duration::from_secs(2))
        );
        let mut malformed = Export::default();
        assert!(malformed
            .read_request(&mut b"NXRS\x09".as_slice(), None)
            .is_err());
    }

    #[test]
    fn recording_bounds_summary_traffic_and_defers_to_queued_samples() {
        let (mut capture, [_, _, mut gnss]) = fixture([None; 2]);
        let now = Instant::now();
        let mut export = Export::default();
        let mut peer = Peer::request(Version::Timed);
        assert!(export.can_offer_summary(&capture, now, false));
        request(&mut export, &mut peer);
        assert!(export.start(&mut capture, now).unwrap());
        assert!(!export.can_offer_summary(&capture, now, false));
        assert!(export.can_offer_summary(&capture, now, true));
        let later = now + Duration::from_secs(1);
        assert!(export.can_offer_summary(&capture, later, false));
        for sequence in 0..16 {
            gnss.record(fix(sequence));
        }
        assert!(!export.can_offer_summary(&capture, later, false));
        let overdue = later + RECORDING_SUMMARY_MAX_DEFER;
        assert!(export.can_offer_summary(&capture, overdue, false));
        peer.steps.push_back(WriteStep::Limit(3));
        export
            .service(&mut capture, &mut peer, later, || None)
            .unwrap();
        assert!(!export.can_offer_summary(&capture, later, false));
        assert!(export.can_offer_summary(&capture, overdue, false));
        export.summary_accepted(overdue);
        assert!(!export.can_offer_summary(&capture, overdue, false));
        assert!(!export.write_pending(&mut peer).unwrap());
        assert_eq!(frames(&peer.output).len(), 1);
        assert!(!export.can_offer_summary(&capture, overdue, false));
    }

    #[test]
    fn completed_suffix_allows_the_next_ready_batch_in_the_same_turn() {
        let (mut capture, [_, _, mut gnss]) = fixture([None; 2]);
        let now = Instant::now();
        let mut export = Export::default();
        let mut peer = Peer::request(Version::Timed);
        request(&mut export, &mut peer);
        assert!(export.start(&mut capture, now).unwrap());
        for sequence in 0..32 {
            gnss.record(fix(sequence));
        }
        peer.steps.push_back(WriteStep::Limit(3));
        export
            .service(&mut capture, &mut peer, now, || None)
            .unwrap();
        assert_eq!(peer.output.len(), 3);
        export
            .service(&mut capture, &mut peer, now, || None)
            .unwrap();
        assert_eq!(frames(&peer.output).len(), 2);
        assert_eq!(export.len, 0);
    }

    #[test]
    fn actual_export_session_preserves_partial_writes_and_full_short_batch_deadlines() {
        for version in [Version::Fixed, Version::Compact, Version::Timed] {
            let (mut capture, [_, _, mut gnss]) = fixture([None; 2]);
            let now = Instant::now();
            let mut export = Export::default();
            let mut peer = Peer::request(version);
            for _ in 0..REQUEST_LEN - 1 {
                export.read_request(&mut peer, None).unwrap();
                assert!(!export.start(&mut capture, now).unwrap());
            }
            export.read_request(&mut peer, None).unwrap();
            assert!(export.start(&mut capture, now).unwrap());
            assert!(!export.start(&mut capture, now).unwrap());
            for sequence in 0..15 {
                gnss.record(fix(sequence));
            }
            export
                .service(&mut capture, &mut peer, now, || None)
                .unwrap();
            assert!(peer.output.is_empty());
            gnss.record(fix(15));
            peer.steps.extend([
                WriteStep::Limit(3),
                WriteStep::Block,
                WriteStep::Limit(1),
                WriteStep::Limit(11),
            ]);
            export
                .service(&mut capture, &mut peer, now, || None)
                .unwrap();
            assert_eq!(peer.output.len(), 3);
            let retained = export.bytes[..export.len].to_vec();
            gnss.record(fix(16));
            export
                .service(&mut capture, &mut peer, now, || None)
                .unwrap();
            assert_eq!(peer.output.len(), 3);
            assert_eq!(&export.bytes[..export.len], retained);
            while export.len != 0 {
                export
                    .service(&mut capture, &mut peer, now, || None)
                    .unwrap();
            }
            let decoded = decode(&peer.output, [None; 2]);
            assert_eq!(
                decoded
                    .iter()
                    .map(|record| record.sequence)
                    .collect::<Vec<_>>(),
                (0..16).collect::<Vec<_>>()
            );
            let first_len = peer.output.len();
            export
                .service(
                    &mut capture,
                    &mut peer,
                    now + version.batch_interval() - Duration::from_nanos(1),
                    || None,
                )
                .unwrap();
            assert_eq!(peer.output.len(), first_len);
            export
                .service(
                    &mut capture,
                    &mut peer,
                    now + version.batch_interval(),
                    || None,
                )
                .unwrap();
            let batches = frames(&peer.output);
            assert_eq!(batches.len(), 2);
            assert_eq!(decode(batches[1], [None; 2])[0].sequence, 16);
        }
    }

    #[test]
    fn terminal_frame_survives_pool_finish_and_backpressure_for_all_versions() {
        for version in [Version::Fixed, Version::Compact, Version::Timed] {
            let (mut capture, [_, _, mut gnss]) = fixture([None; 2]);
            let now = Instant::now();
            let mut export = Export::default();
            let mut peer = Peer::request(version);
            request(&mut export, &mut peer);
            assert!(export.start(&mut capture, now).unwrap());
            for sequence in 0..=512 {
                gnss.record(fix(sequence));
            }
            for _ in 0..32 {
                export
                    .service(&mut capture, &mut peer, now, || None)
                    .unwrap();
            }
            let accepted: Vec<_> = frames(&peer.output)
                .into_iter()
                .flat_map(|bytes| decode(bytes, [None; 2]))
                .map(|record| record.sequence)
                .collect();
            assert_eq!(accepted, (0..512).collect::<Vec<_>>());
            let accepted_bytes = peer.output.len();
            peer.steps.push_back(WriteStep::Block);
            export
                .service(&mut capture, &mut peer, now, || None)
                .unwrap();
            assert!(export.next.is_none());
            assert!(!capture.retirement_pending());
            assert_eq!(peer.output.len(), accepted_bytes);
            let terminal = if version == Version::Fixed {
                vec![0xa5, 1, 0, 0]
            } else {
                vec![0xa5, version as u8, 5, 0, 3, 0, 2, 0, 0]
            };
            assert_eq!(&export.bytes[..export.len], terminal);
            gnss.record(fix(999)); // Closed epoch cannot append after its terminal.
            peer.steps
                .extend([WriteStep::Limit(1), WriteStep::Block, WriteStep::Limit(2)]);
            while export.len != 0 {
                export
                    .service(&mut capture, &mut peer, now, || None)
                    .unwrap();
            }
            assert_eq!(&peer.output[accepted_bytes..], terminal);
            export
                .service(
                    &mut capture,
                    &mut peer,
                    now + Duration::from_secs(1),
                    || None,
                )
                .unwrap();
            assert_eq!(peer.output.len(), accepted_bytes + terminal.len());

            // A new connection parses and starts a new epoch without replaying
            // the old record or terminal into its byte stream.
            let mut reopened = Export::default();
            let mut next_peer = Peer::request(version);
            request(&mut reopened, &mut next_peer);
            assert!(reopened.start(&mut capture, now).unwrap());
            gnss.record(fix(1_000));
            reopened
                .service(
                    &mut capture,
                    &mut next_peer,
                    now + version.batch_interval(),
                    || None,
                )
                .unwrap();
            assert_eq!(decode(&next_peer.output, [None; 2])[0].sequence, 1_000);
        }
    }

    #[test]
    fn new_request_waits_for_old_admission_without_blocking_or_reusing_it() {
        let (mut capture, [primary, _, mut gnss]) = fixture([None; 2]);
        capture.enable().unwrap();
        let paused = pause_record(primary, imu(0, 10, 100));
        capture.finish();
        assert!(capture.retirement_pending());
        let now = Instant::now();
        let mut export = Export::default();
        let mut peer = Peer::request(Version::Timed);
        request(&mut export, &mut peer);
        assert!(!export.start(&mut capture, now).unwrap());
        export
            .service(
                &mut capture,
                &mut peer,
                now + Duration::from_secs(1),
                || None,
            )
            .unwrap();
        assert!(peer.output.is_empty());
        let _primary = paused.release();
        assert!(!capture.retire());
        assert!(export.start(&mut capture, now).unwrap());
        gnss.record(fix(20));
        export
            .service(
                &mut capture,
                &mut peer,
                now + Version::Timed.batch_interval(),
                || None,
            )
            .unwrap();
        let values = decode(&peer.output, [None; 2]);
        assert_eq!(values.len(), 1);
        assert_eq!((values[0].source, values[0].sequence), (2, 20));
    }

    #[test]
    fn invalid_requests_and_transport_failures_do_not_advance_pending_bytes() {
        for invalid in [b"NXRS\x00".as_slice(), b"NXRT\x03".as_slice()] {
            let mut export = Export::default();
            let mut input = invalid;
            assert_eq!(
                export.read_request(&mut input, None).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
        for (step, kind) in [
            (WriteStep::Zero, io::ErrorKind::WriteZero),
            (WriteStep::Fail, io::ErrorKind::BrokenPipe),
        ] {
            let (mut capture, [_, _, mut gnss]) = fixture([None; 2]);
            let now = Instant::now();
            let mut export = Export::default();
            let mut peer = Peer::request(Version::Fixed);
            request(&mut export, &mut peer);
            export.start(&mut capture, now).unwrap();
            gnss.record(fix(1));
            peer.steps.push_back(step);
            assert_eq!(
                export
                    .service(
                        &mut capture,
                        &mut peer,
                        now + Version::Fixed.batch_interval(),
                        || None,
                    )
                    .unwrap_err()
                    .kind(),
                kind
            );
            assert!(peer.output.is_empty());
            assert_eq!(export.sent, 0);
            assert_ne!(export.len, 0);
            capture.finish();
            assert!(!capture.retirement_pending());
        }
    }
}
