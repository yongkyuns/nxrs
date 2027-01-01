//! Bounded record and live-data exchange on an authenticated BLE lifetime.
//! The existing product owner progresses Pairing, delivery and flash reads.
mod wire;

use super::{Listener, Pairing};
use recording::{Cursor, Record, RecordMeta};
use std::{
    io::{self, Read, Write},
    num::NonZeroU32,
    time::{Duration, Instant},
};
use wire::{
    CONTROL, HEADER, HISTORY_PREFIX, Incoming, LIVE, MAX_BODY, META_BYTES, POSITION_BYTES, RECORD,
    ReceiveStep, Receiver, STATUS,
};

pub use wire::{MAX_CONTROL_BYTES, MAX_HISTORY_CHUNK_BYTES, MAX_LIVE_BYTES};

const SEND_TIMEOUT: Duration = Duration::from_millis(500);
const HISTORY_SEND_TIMEOUT: Duration = Duration::from_millis(100);
const HISTORY_PROGRESS_TIMEOUT: Duration = Duration::from_secs(5);

/// Running-program identity allocated by the authenticated Pairing handshake.
pub type Peer = NonZeroU32;

/// Authenticated product-owned command delivered by the transfer protocol.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Control {
    /// Identity of the peer that submitted the command.
    pub peer: Peer,
    /// Command correlation ID scoped to the peer lifetime.
    pub id: u32,
    bytes: [u8; MAX_CONTROL_BYTES],
    len: u8,
}

impl Control {
    /// Product-owned command or reply bytes. Recheck peer validity at action use.
    pub fn payload(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
}

/// A live sensor block lost before delivery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LiveLoss {
    /// Authenticated connection identity of the affected peer.
    pub peer: Peer,
    /// Source stream identifier.
    pub stream_id: u64,
    /// Source sample offset of the expired block.
    pub first_sample: u64,
}

/// Outcome of one bounded transfer progress call.
#[derive(Default, Debug)]
pub struct Turn {
    /// A read, write or flush advanced. Schedule another bounded turn after
    /// product events; when false, wait for readiness or a deadline.
    pub progressed: bool,
    /// An admitted control command for the owner, if available.
    pub control: Option<Control>,
    /// A queued live block expired before any of its bytes were admitted.
    pub expired_live: Option<LiveLoss>,
}

/// A peer request for a chunk of retained recording history.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HistoryDemand {
    /// Authenticated peer that issued the demand.
    pub peer: Peer,
    /// Request identifier for matching the history reply.
    pub id: u32,
    /// Record cursor selected by the peer.
    pub cursor: Cursor,
    /// Byte offset in the requested record.
    pub offset: u32,
}

/// Wire status when a history chunk cannot be delivered.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HistoryStatus {
    /// The requested record has expired from retention.
    Expired = 1,
    /// The record has not been committed.
    NotCommitted = 2,
    /// The record has no complete commit.
    Incomplete = 3,
    /// Record metadata or payload validation failed.
    Corrupt = 4,
    /// The requested history cannot establish a unique record identity.
    AmbiguousIdentity = 5,
    /// The recording source is unavailable.
    Unavailable = 6,
    /// The requested cursor belongs to a different history.
    WrongHistory = 7,
    /// The requested offset does not identify valid payload bytes.
    InvalidOffset = 8,
}

/// Reason a transfer item could not be admitted for sending.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OfferError {
    /// The item belongs to a retired or replaced peer.
    StalePeer,
    /// The bounded admission slot is occupied.
    Busy,
    /// The item exceeds the supported payload capacity.
    TooLarge,
    /// The supplied item violates its wire or metadata contract.
    Invalid,
    /// The item's delivery deadline has elapsed.
    Expired,
    /// The transfer sequence space is exhausted.
    SequenceExhausted,
    /// The reply no longer matches the outstanding history demand.
    StaleDemand,
}

/// Terminal transfer protocol or stream error.
#[derive(Debug)]
pub enum Error {
    /// Underlying byte-stream I/O failed.
    Io(io::Error),
    /// An incoming transfer frame is invalid.
    InvalidFrame,
    /// An incoming sequence is repeated or out of order.
    Replay,
    /// A history reply does not match expected demand state.
    UnexpectedHistory,
    /// Transfer send or history progress exceeded its deadline.
    Timeout,
    /// The authenticated peer lifetime has ended.
    PeerRetired,
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<io::ErrorKind> for Error {
    fn from(kind: io::ErrorKind) -> Self {
        io::Error::from(kind).into()
    }
}

#[derive(Clone, Copy)]
enum Lane {
    Control,
    Live,
    History,
}

enum OutputStep {
    Blocked,
    Progress,
    Complete,
}

struct Output<const N: usize> {
    bytes: [u8; N],
    len: usize,
    sent: usize,
    deadline: Option<Instant>,
}

impl<const N: usize> Default for Output<N> {
    fn default() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
            sent: 0,
            deadline: None,
        }
    }
}

impl<const N: usize> Output<N> {
    fn busy(&self) -> bool {
        self.len != 0
    }

    fn begin(&mut self, kind: u8, id: u32, size: usize, deadline: Option<Instant>) -> &mut [u8] {
        self.len = HEADER + size;
        self.sent = 0;
        self.deadline = deadline;
        wire::header(&mut self.bytes, kind, id, size);
        &mut self.bytes[HEADER..self.len]
    }

    fn reset(&mut self) {
        self.bytes[..self.len].fill(0);
        self.len = 0;
        self.sent = 0;
        self.deadline = None;
    }

    fn expired(&self, now: Instant) -> bool {
        self.deadline.is_some_and(|deadline| now >= deadline)
    }

    /// Retain one immutable frame through partial TLS writes and flush.
    fn step(&mut self, io: &mut impl PeerIo, now: Instant) -> Result<OutputStep, Error> {
        if self.expired(now) {
            return Err(Error::Timeout);
        }
        let result = if self.sent == self.len {
            match io.flush() {
                Ok(()) => Ok(OutputStep::Complete),
                Err(error) if retry(&error) => Ok(OutputStep::Blocked),
                Err(error) => Err(error.into()),
            }
        } else {
            match io.write(&self.bytes[self.sent..self.len]) {
                Ok(0) => Err(io::ErrorKind::WriteZero.into()),
                Ok(count) if count <= self.len - self.sent => {
                    self.sent += count;
                    Ok(OutputStep::Progress)
                }
                Ok(_) => Err(Error::InvalidFrame),
                Err(error) if retry(&error) => Ok(OutputStep::Blocked),
                Err(error) => Err(error.into()),
            }
        };
        if result.is_ok() && self.expired(now.max(Instant::now())) {
            return Err(Error::Timeout);
        }
        result
    }
}

fn retry(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

#[derive(Clone, Copy)]
enum HistoryState {
    Idle,
    Requested {
        demand: HistoryDemand,
        claimed: bool,
        total: Option<u32>,
    },
    Sending {
        demand: HistoryDemand,
        next: Option<u32>,
        total: u32,
    },
    AwaitAck {
        demand: HistoryDemand,
        next: u32,
        total: u32,
    },
}

/// One transfer operation for a caller-owned Pairing. A replacement peer
/// discards all old partial frames, pending commands and history progress.
/// No shared queue, allocator or new execution owner.
pub struct Transfer {
    peer: Option<Peer>,
    last_request: u32,
    next_control: u32,
    receiver: Receiver,
    active: Option<Lane>,
    control: Output<{ HEADER + MAX_CONTROL_BYTES }>,
    live: Output<{ HEADER + MAX_BODY }>,
    live_key: Option<LiveLoss>,
    live_flush_until: Option<Instant>,
    history: Output<{ HEADER + MAX_BODY }>,
    history_state: HistoryState,
    history_deadline: Option<Instant>,
}

impl Default for Transfer {
    fn default() -> Self {
        Self {
            peer: None,
            last_request: 0,
            next_control: 1,
            receiver: Receiver::default(),
            active: None,
            control: Output::default(),
            live: Output::default(),
            live_key: None,
            live_flush_until: None,
            history: Output::default(),
            history_state: HistoryState::Idle,
            history_deadline: None,
        }
    }
}

impl Transfer {
    /// Last observed authenticated lifetime. Recheck Pairing at actual use.
    pub fn peer(&self) -> Option<Peer> {
        self.peer
    }

    /// Advance authentication and a bounded read/write/flush turn. The
    /// caller keeps its existing operation owner and transport readiness wait.
    /// On error the current peer is retired, never replaced by plaintext.
    pub fn service<L: Listener>(
        &mut self,
        pairing: &mut Pairing<'_, L>,
        now: Instant,
    ) -> Result<Turn, Error> {
        self.service_peer(pairing, now)
    }

    /// An admitted live frame still has bytes or a flush outstanding.
    /// Product terminal controls that depend on these bytes must wait.
    pub fn live_pending(&self) -> bool {
        self.live.busy() || self.live_flush_until.is_some()
    }

    /// An admitted control frame still has bytes or a flush outstanding.
    pub fn control_pending(&self) -> bool {
        self.control.busy()
    }

    /// A history request, output frame or acknowledgement remains outstanding.
    /// A product revoking access can retire the authenticated connection.
    pub fn history_pending(&self) -> bool {
        !matches!(self.history_state, HistoryState::Idle)
    }

    /// A received frame has started but its body has not yet been admitted.
    /// Product phase transitions can exclude the remainder of that frame.
    pub fn incoming_pending(&self) -> bool {
        self.receiver.deadline().is_some()
    }

    /// Retire the expected authenticated connection and immediately discard
    /// its transfer state. A stale generation cannot retire its replacement.
    pub fn retire<L: Listener>(
        &mut self,
        pairing: &mut Pairing<'_, L>,
        peer: Peer,
    ) -> Result<(), OfferError> {
        self.retire_expected(pairing, peer)
    }

    fn retire_expected(&mut self, io: &mut impl PeerIo, peer: Peer) -> Result<(), OfferError> {
        self.check_peer(peer)?;
        if io.peer() != Some(peer) {
            return Err(OfferError::StalePeer);
        }
        io.retire();
        self.sync_peer(None);
        Ok(())
    }

    /// Earliest protocol deadline. Combine with Pairing expiry, transport
    /// readiness/retry and the product's existing event wake.
    pub fn next_deadline(&self) -> Option<Instant> {
        [
            self.receiver.deadline(),
            self.control.deadline,
            self.live.deadline,
            self.live_flush_until,
            self.history.deadline,
            self.history_deadline,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Schedule the next bounded owner turn. A notifying authenticated link
    /// uses its readiness wake and retained retry/receive deadlines. Only an
    /// active handshake or transport without qualified readiness needs the
    /// existing short fallback. Product owners combine this with local waits.
    pub fn next_wake<L: Listener>(
        &self,
        pairing: &Pairing<'_, L>,
        now: Instant,
        progressed: bool,
    ) -> Instant {
        if progressed {
            return now;
        }
        let poll = now + Duration::from_millis(15);
        let transport = if pairing.active() {
            let input_wait = pairing
                .connection()
                .and_then(|connection| connection.read_wait_until());
            if pairing.notifying() {
                let retry = pairing
                    .notification_retry_at(poll)
                    .map(|retry| if retry <= now { poll } else { retry });
                input_wait.map_or(Some(poll), |deadline| {
                    Some(retry.map_or(deadline, |retry| retry.min(deadline)))
                })
            } else {
                Some(poll)
            }
        } else {
            pairing
                .idle_retry_at()
                .map(|retry| if retry <= now { poll } else { retry })
        };
        [Some(pairing.expires()), self.next_deadline(), transport]
            .into_iter()
            .flatten()
            .min()
            .expect("lease has a deadline")
    }

    fn check_peer(&self, peer: Peer) -> Result<(), OfferError> {
        if self.peer == Some(peer) {
            Ok(())
        } else {
            Err(OfferError::StalePeer)
        }
    }

    fn sync_peer(&mut self, peer: Option<Peer>) {
        if peer == self.peer {
            return;
        }
        self.peer = peer;
        self.last_request = 0;
        self.next_control = 1;
        self.receiver.reset();
        self.active = None;
        self.control.reset();
        self.live.reset();
        self.live_key = None;
        self.live_flush_until = None;
        self.history.reset();
        self.history_state = HistoryState::Idle;
        self.history_deadline = None;
    }

    /// Queue an opaque product control message. IDs are monotonic within
    /// this authenticated lifetime. Busy changes neither queue nor sequence.
    pub fn offer_control(
        &mut self,
        peer: Peer,
        payload: &[u8],
        now: Instant,
    ) -> Result<u32, OfferError> {
        self.check_peer(peer)?;
        if payload.is_empty() {
            return Err(OfferError::Invalid);
        }
        if payload.len() > MAX_CONTROL_BYTES {
            return Err(OfferError::TooLarge);
        }
        if self.control.busy() {
            return Err(OfferError::Busy);
        }
        let id = self.next_control;
        let next = id.checked_add(1).ok_or(OfferError::SequenceExhausted)?;
        let deadline = now.checked_add(SEND_TIMEOUT).ok_or(OfferError::Expired)?;
        self.control
            .begin(CONTROL, id, payload.len(), Some(deadline))
            .copy_from_slice(payload);
        self.next_control = next;
        Ok(id)
    }

    /// Queue one fresh live block. Rejection leaves payload ownership with
    /// the caller; a lost block's source sequence stays explicit.
    pub fn offer_live(
        &mut self,
        peer: Peer,
        meta: RecordMeta,
        payload: &[u8],
        deadline: Instant,
        now: Instant,
    ) -> Result<(), OfferError> {
        self.check_peer(peer)?;
        if payload.is_empty() {
            return Err(OfferError::Invalid);
        }
        if payload.len() > MAX_LIVE_BYTES {
            return Err(OfferError::TooLarge);
        }
        if self.live.busy() {
            return Err(OfferError::Busy);
        }
        if deadline <= now {
            return Err(OfferError::Expired);
        }
        let mut prefix = [0; META_BYTES];
        wire::metadata(&mut prefix, meta)?;
        let deadline = deadline.min(now.checked_add(SEND_TIMEOUT).ok_or(OfferError::Expired)?);
        let body = self
            .live
            .begin(LIVE, 0, META_BYTES + payload.len(), Some(deadline));
        body[..META_BYTES].copy_from_slice(&prefix);
        body[META_BYTES..].copy_from_slice(payload);
        self.live_key = Some(LiveLoss {
            peer,
            stream_id: meta.stream_id,
            first_sample: meta.first_sample,
        });
        Ok(())
    }

    /// Claim one history demand; read its record on the storage owner.
    /// Valid until the history deadline or peer replacement. A claimed demand
    /// retains no record bytes.
    pub fn take_history_request(&mut self) -> Option<HistoryDemand> {
        if let HistoryState::Requested {
            demand,
            claimed: false,
            total,
        } = self.history_state
        {
            self.history_state = HistoryState::Requested {
                demand,
                claimed: true,
                total,
            };
            Some(demand)
        } else {
            None
        }
    }

    fn check_demand(&self, demand: HistoryDemand) -> Result<Option<u32>, OfferError> {
        self.check_peer(demand.peer)?;
        match self.history_state {
            HistoryState::Requested {
                demand: current,
                claimed: true,
                total,
            } if current == demand => Ok(total),
            _ => Err(OfferError::StaleDemand),
        }
    }

    /// Supply bytes of the requested committed record. Copy only one bounded
    /// chunk; the next request is made after the peer acknowledges its exact
    /// end offset. Keep the record read/validation outside radio service.
    pub fn offer_history(
        &mut self,
        demand: HistoryDemand,
        record: Record,
        payload: &[u8],
    ) -> Result<(), OfferError> {
        let expected_total = self.check_demand(demand)?;
        if record.cursor != demand.cursor || record.len != payload.len() {
            return Err(OfferError::Invalid);
        }
        let total = u32::try_from(record.len).map_err(|_| OfferError::TooLarge)?;
        if demand.offset >= total || expected_total.is_some_and(|expected| expected != total) {
            return Err(OfferError::Invalid);
        }
        let mut prefix = [0; HISTORY_PREFIX];
        wire::position(&mut prefix, demand);
        prefix[POSITION_BYTES..POSITION_BYTES + 4].copy_from_slice(&total.to_le_bytes());
        wire::metadata(&mut prefix[POSITION_BYTES + 4..], record.meta)?;
        let count = (total - demand.offset).min(MAX_HISTORY_CHUNK_BYTES as u32);
        let next = demand.offset + count;
        let body = self
            .history
            .begin(RECORD, demand.id, HISTORY_PREFIX + count as usize, None);
        body[..HISTORY_PREFIX].copy_from_slice(&prefix);
        body[HISTORY_PREFIX..].copy_from_slice(&payload[demand.offset as usize..next as usize]);
        self.history_state = HistoryState::Sending {
            demand,
            next: Some(next),
            total,
        };
        Ok(())
    }

    /// End an unfulfillable history request with an explicit reason.
    pub fn offer_history_status(
        &mut self,
        demand: HistoryDemand,
        status: HistoryStatus,
    ) -> Result<(), OfferError> {
        self.check_demand(demand)?;
        let body = self
            .history
            .begin(STATUS, demand.id, POSITION_BYTES + 1, None);
        wire::position(body, demand);
        body[POSITION_BYTES] = status as u8;
        self.history_state = HistoryState::Sending {
            demand,
            next: None,
            total: 0,
        };
        Ok(())
    }

    fn accept(
        &mut self,
        incoming: Incoming,
        peer: Peer,
        now: Instant,
    ) -> Result<Option<Control>, Error> {
        match incoming {
            Incoming::Control(control) => {
                self.admit_request(control.id)?;
                Ok(Some(control))
            }
            Incoming::Resume { id, cursor, offset } => {
                self.admit_request(id)?;
                if !matches!(self.history_state, HistoryState::Idle) {
                    return Err(Error::UnexpectedHistory);
                }
                self.history_deadline = Some(
                    now.checked_add(HISTORY_PROGRESS_TIMEOUT)
                        .ok_or(Error::Timeout)?,
                );
                self.history_state = HistoryState::Requested {
                    demand: HistoryDemand {
                        peer,
                        id,
                        cursor,
                        offset,
                    },
                    claimed: false,
                    total: None,
                };
                Ok(None)
            }
            Incoming::Ack { id, cursor, offset } => {
                let HistoryState::AwaitAck {
                    mut demand,
                    next,
                    total,
                } = self.history_state
                else {
                    return Err(Error::UnexpectedHistory);
                };
                if demand.id != id || demand.cursor != cursor || offset != next {
                    return Err(Error::UnexpectedHistory);
                }
                demand.offset = next;
                self.history_state = if next == total {
                    self.history_deadline = None;
                    HistoryState::Idle
                } else {
                    self.history_deadline = Some(
                        now.checked_add(HISTORY_PROGRESS_TIMEOUT)
                            .ok_or(Error::Timeout)?,
                    );
                    HistoryState::Requested {
                        demand,
                        claimed: false,
                        total: Some(total),
                    }
                };
                Ok(None)
            }
        }
    }

    fn admit_request(&mut self, id: u32) -> Result<(), Error> {
        if id <= self.last_request {
            return Err(Error::Replay);
        }
        self.last_request = id;
        Ok(())
    }

    fn expire_queued_live(&mut self, now: Instant) -> Option<LiveLoss> {
        let queued = self.live_flush_until.is_some() || !matches!(self.active, Some(Lane::Live));
        if queued && self.live.expired(now) {
            self.live.reset();
            self.live_key.take()
        } else {
            None
        }
    }

    fn write_step(&mut self, io: &mut impl PeerIo, now: Instant) -> Result<bool, Error> {
        // TLS has accepted the preceding live frame, so its plaintext
        // storage can hold one fresh frame while the ciphertext drains.
        // The active lane and original deadline still protect its flush.
        if let Some(deadline) = self.live_flush_until {
            if now >= deadline {
                return Err(Error::Timeout);
            }
            let complete = match io.flush() {
                Ok(()) => true,
                Err(error) if retry(&error) => false,
                Err(error) => return Err(error.into()),
            };
            if now.max(Instant::now()) >= deadline {
                return Err(Error::Timeout);
            }
            if complete {
                self.live_flush_until = None;
                self.active = None;
            }
            return Ok(complete);
        }

        let lane = match self.active {
            Some(lane) => lane,
            None if self.control.busy() => Lane::Control,
            None if self.live.busy() => Lane::Live,
            None if self.history.busy() => {
                self.history.deadline = Some(
                    now.checked_add(HISTORY_SEND_TIMEOUT)
                        .ok_or(Error::Timeout)?
                        .min(self.history_deadline.ok_or(Error::UnexpectedHistory)?),
                );
                Lane::History
            }
            None => return Ok(false),
        };
        self.active = Some(lane);
        let step = match lane {
            Lane::Control => self.control.step(io, now)?,
            Lane::Live => self.live.step(io, now)?,
            Lane::History => self.history.step(io, now)?,
        };
        if matches!(lane, Lane::Live)
            && matches!(step, OutputStep::Progress)
            && self.live.sent == self.live.len
        {
            self.live_flush_until = self.live.deadline;
            self.live.reset();
            self.live_key = None;
        }
        if matches!(step, OutputStep::Complete) {
            self.active = None;
            match lane {
                Lane::Control => self.control.reset(),
                Lane::Live => {
                    self.live.reset();
                    self.live_key = None;
                }
                Lane::History => {
                    self.history.reset();
                    let HistoryState::Sending {
                        demand,
                        next,
                        total,
                    } = self.history_state
                    else {
                        return Err(Error::UnexpectedHistory);
                    };
                    self.history_state = match next {
                        Some(next) => HistoryState::AwaitAck {
                            demand,
                            next,
                            total,
                        },
                        None => {
                            self.history_deadline = None;
                            HistoryState::Idle
                        }
                    };
                }
            }
        }
        Ok(!matches!(step, OutputStep::Blocked))
    }

    fn service_peer(&mut self, io: &mut impl PeerIo, now: Instant) -> Result<Turn, Error> {
        let result = self.progress(io, now);
        if result.is_err() {
            io.retire();
            self.sync_peer(None);
        }
        result
    }

    fn progress(&mut self, io: &mut impl PeerIo, now: Instant) -> Result<Turn, Error> {
        if self.live_flush_until.is_some_and(|deadline| now >= deadline)
            && io.peer() == self.peer
        {
            return Err(Error::Timeout);
        }
        io.poll(now)?;
        let peer = io.peer();
        self.sync_peer(peer);
        let mut turn = Turn::default();
        let Some(peer) = peer else {
            return Ok(turn);
        };
        let now = now.max(Instant::now());
        if self
            .receiver
            .deadline()
            .into_iter()
            .chain(self.history_deadline)
            .any(|deadline| now >= deadline)
        {
            return Err(Error::Timeout);
        }
        turn.expired_live = self.expire_queued_live(now);
        // A partial TLS write must keep its immutable input until accepted.
        // Service incoming requests before choosing the next outgoing frame.
        if self.active.is_none() {
            let incoming = self.receiver.step(peer, now, |bytes| io.read(bytes))?;
            if io.peer() != Some(peer) {
                return Err(Error::PeerRetired);
            }
            turn.progressed = !matches!(incoming, ReceiveStep::Blocked);
            if let ReceiveStep::Complete(incoming) = incoming {
                let now = now.max(Instant::now());
                if self
                    .history_deadline
                    .is_some_and(|deadline| now >= deadline)
                {
                    return Err(Error::Timeout);
                }
                turn.control = self.accept(incoming, peer, now)?;
            }
        }
        if io.peer() != Some(peer) {
            return Err(Error::PeerRetired);
        }
        let now = now.max(Instant::now());
        if self
            .history_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            return Err(Error::Timeout);
        }
        if turn.expired_live.is_none() {
            turn.expired_live = self.expire_queued_live(now);
        }
        turn.progressed |= self.write_step(io, now)?;
        if io.peer() != Some(peer) {
            return Err(Error::PeerRetired);
        }
        Ok(turn)
    }
}

// The actual public path always supplies the authenticated Pairing lifetime.
// This private adapter allows deterministic transport/credit fault tests to
// cover the same protocol operations without exporting an unsigned path.
trait PeerIo {
    fn poll(&mut self, now: Instant) -> io::Result<()>;
    fn peer(&self) -> Option<Peer>;
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize>;
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize>;
    fn flush(&mut self) -> io::Result<()>;
    fn retire(&mut self);
}

impl<L: Listener> PeerIo for Pairing<'_, L> {
    fn poll(&mut self, now: Instant) -> io::Result<()> {
        Pairing::poll(self, now)
    }
    fn peer(&self) -> Option<Peer> {
        self.authenticated_peer()
    }
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.connection_mut()
            .ok_or(io::ErrorKind::NotConnected)?
            .read(bytes)
    }
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.connection_mut()
            .ok_or(io::ErrorKind::NotConnected)?
            .write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.connection_mut()
            .ok_or(io::ErrorKind::NotConnected)?
            .flush()
    }
    fn retire(&mut self) {
        Pairing::retire(self);
    }
}

#[cfg(test)]
mod tests;
