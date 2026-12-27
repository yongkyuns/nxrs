//! Portable voice wearable product owner. Input, microphone and authenticated
//! transfer lifetimes are composed by the application entry point.
#![forbid(unsafe_code)]

pub mod ble;
pub mod entry;
mod gesture;
pub use gesture::Gesture;
mod peer;
mod record;
pub mod runtime;

use audio::{OrderedBlock, OrderedError, OrderedFault, SAMPLES_PER_BLOCK, codec::ima_adpcm};
use connectivity::ble::transfer::{HistoryDemand, HistoryStatus};
use flash::Partition;
use peer::Live;
pub use peer::{
    AssistantPeer, Command, LIVE_DEADLINE_US, LiveOutcome, PeerError, PendingReason, Reply,
};
use recording::{Cursor, History, Record, RecordMeta};
use std::num::NonZeroU32;

pub use record::{
    AUDIO_FORMAT, ClipEnd, END_BYTES, END_FORMAT, EndReason, MAX_BATCH_BYTES, VERSION,
};

pub const REPLY_TIMEOUT_US: u64 = 5_000_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    PushToTalk,
    Memo,
    Extended,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Input {
    /// Latest debounced primary-button state. An initial released state is
    /// required before this owner will admit explicit user actions.
    Button(bool),
    BeginMemo,
    BeginExtended,
    /// Explicit local permission to sync committed records with the current peer.
    BeginSync,
    EndSync,
    Stop,
    Cancel,
    InputLost,
    FeedbackFailed,
    PowerAllowed(bool),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SessionId(u64);

impl SessionId {
    pub fn get(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Directive {
    None,
    /// Publish Acquiring feedback before opening the microphone. If feedback
    /// cannot be shown, do not open; report FeedbackFailed and retire.
    Open(SessionId),
    Stop(SessionId),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BlockResult {
    /// Admission to product staging, not a durable commit.
    pub admitted: bool,
    pub directive: Directive,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StartError {
    InvalidBuffer,
    Busy,
    Unarmed,
    LowBattery,
    NoPeer,
    Full,
    PreserveRequired,
    IdExhausted,
    Storage(recording::Error),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    Capture(OrderedError),
    Discontinuous { expected: u64, actual: u64 },
    Timestamp,
    UnexpectedEnd,
    CaptureTimeout,
    InputLost,
    FeedbackFailed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StorageFailure {
    pub attempted: Option<Cursor>,
    pub error: recording::Error,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Completion {
    pub clip_id: u64,
    pub end: ClipEnd,
    /// Some only when the terminal event itself was durably committed.
    pub terminal: Option<Cursor>,
    pub live: LiveOutcome,
    pub accepted_samples: u64,
    pub fault: Option<Fault>,
    pub storage_failure: Option<StorageFailure>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Feedback {
    Idle,
    Acquiring,
    Recording,
    Finishing,
    AwaitingReply,
    Committed,
    Pending,
    Error,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
pub struct Progress {
    pub accepted_samples: u64,
    pub committed_samples: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Acquiring,
    Recording,
    Finishing(EndReason),
}

struct Active {
    id: SessionId,
    clip_id: u64,
    mode: Mode,
    phase: Phase,
    live: Live,
    progress: Progress,
    remaining_records: u32,
    batch_blocks: usize,
    first_timestamp_us: u64,
    last_timestamp_us: Option<u64>,
    first_unavailable: Option<u64>,
    fault: Option<Fault>,
    storage_failure: Option<StorageFailure>,
}

struct Waiting {
    command: Command,
    deadline_us: u64,
    done: Completion,
}

enum State {
    Idle,
    Active(Active),
    Waiting(Waiting),
}

/// One application execution owner. Its caller drains the HAL's bounded
/// consumer endpoint and passes complete blocks here in a service turn.
/// Never call this from the microphone's acquisition callback.
pub struct Voice<'a, P: Partition, T: AssistantPeer> {
    history: History<P>,
    peer: T,
    batch: &'a mut [u8],
    scratch: &'a mut [u8],
    batch_limit: usize,
    state: State,
    last: Option<Completion>,
    next_session: u64,
    button_down: bool,
    armed: bool,
    power_allowed: bool,
    start_error: Option<StartError>,
    history_peer: Option<NonZeroU32>,
    history_record: Option<Record>,
}

impl<'a, P: Partition, T: AssistantPeer> Voice<'a, P, T> {
    pub fn new(
        history: History<P>,
        peer: T,
        batch: &'a mut [u8],
        scratch: &'a mut [u8],
    ) -> Result<Self, StartError> {
        let batch_limit = batch
            .len()
            .min(MAX_BATCH_BYTES)
            .min(history.max_payload_bytes())
            / ima_adpcm::BLOCK_BYTES;
        if batch_limit == 0 || scratch.len() < history.min_scratch_bytes() {
            return Err(StartError::InvalidBuffer);
        }
        Ok(Self {
            history,
            peer,
            batch,
            scratch,
            batch_limit,
            state: State::Idle,
            last: None,
            next_session: 1,
            button_down: false,
            armed: false,
            power_allowed: false,
            start_error: None,
            history_peer: None,
            history_record: None,
        })
    }

    pub fn feedback(&self) -> Feedback {
        match &self.state {
            State::Active(active) => match active.phase {
                Phase::Acquiring => Feedback::Acquiring,
                Phase::Recording => Feedback::Recording,
                Phase::Finishing(_) => Feedback::Finishing,
            },
            State::Waiting(_) => Feedback::AwaitingReply,
            State::Idle => match &self.last {
                Some(done) if done.fault.is_some() || done.storage_failure.is_some() => {
                    Feedback::Error
                }
                Some(done) if done.terminal.is_none() => Feedback::Idle,
                Some(done) if matches!(done.live, LiveOutcome::Pending(_)) => Feedback::Pending,
                Some(_) => Feedback::Committed,
                None => Feedback::Idle,
            },
        }
    }

    pub fn progress(&self) -> Progress {
        match &self.state {
            State::Active(active) => active.progress,
            _ => Progress::default(),
        }
    }

    pub fn completion(&self) -> Option<&Completion> {
        match &self.state {
            State::Waiting(waiting) => Some(&waiting.done),
            _ => self.last.as_ref(),
        }
    }

    pub fn next_deadline_us(&self) -> Option<u64> {
        match &self.state {
            State::Waiting(waiting) => Some(waiting.deadline_us),
            _ => None,
        }
    }

    pub fn start_error(&self) -> Option<StartError> {
        self.start_error
    }

    pub fn input(&mut self, input: Input, now_us: u64) -> Result<Directive, StartError> {
        let result = self.apply_input(input, now_us);
        match result {
            Ok(Directive::Open(_)) => self.start_error = None,
            Err(error) => self.start_error = Some(error),
            _ => {}
        }
        result
    }

    fn apply_input(&mut self, input: Input, now_us: u64) -> Result<Directive, StartError> {
        self.tick(now_us);
        match input {
            Input::Button(pressed) => {
                if !pressed {
                    self.armed = true;
                    let released = self.button_down;
                    self.button_down = false;
                    if released
                        && matches!(&self.state, State::Active(active) if active.mode == Mode::PushToTalk)
                    {
                        return Ok(self.request_stop(EndReason::Finished, now_us));
                    }
                } else if !self.button_down {
                    self.button_down = true;
                    if self.armed && matches!(self.state, State::Idle) {
                        return self.start(Mode::PushToTalk, now_us);
                    }
                }
            }
            Input::BeginMemo => return self.start(Mode::Memo, now_us),
            Input::BeginExtended => return self.start(Mode::Extended, now_us),
            Input::BeginSync => return self.begin_sync(),
            Input::EndSync => self.revoke_history(now_us),
            Input::Stop => return Ok(self.request_stop(EndReason::Finished, now_us)),
            Input::Cancel => {
                self.revoke_history(now_us);
                self.cancel_waiting(PendingReason::Interrupted, now_us);
                return Ok(self.request_stop(EndReason::Cancelled, now_us));
            }
            Input::InputLost | Input::FeedbackFailed => {
                self.revoke_history(now_us);
                let (why, fault) = if input == Input::InputLost {
                    self.armed = false;
                    self.button_down = false;
                    (EndReason::InputLost, Fault::InputLost)
                } else {
                    (EndReason::FeedbackFailed, Fault::FeedbackFailed)
                };
                self.cancel_waiting(PendingReason::Interrupted, now_us);
                if let State::Active(active) = &mut self.state {
                    active.fault.get_or_insert(fault);
                }
                return Ok(self.request_stop(why, now_us));
            }
            Input::PowerAllowed(allowed) => {
                self.power_allowed = allowed;
                if !allowed {
                    self.revoke_history(now_us);
                    self.cancel_waiting(PendingReason::Interrupted, now_us);
                    return Ok(self.request_stop(EndReason::LowBattery, now_us));
                }
            }
        }
        Ok(Directive::None)
    }

    /// Whether work is active or the current peer has a history grant.
    pub fn power_sensitive(&self) -> bool {
        !matches!(self.state, State::Idle) || self.history_peer.is_some()
    }

    fn begin_sync(&mut self) -> Result<Directive, StartError> {
        if !matches!(self.state, State::Idle) {
            return Err(StartError::Busy);
        }
        if !self.armed {
            return Err(StartError::Unarmed);
        }
        if !self.power_allowed {
            return Err(StartError::LowBattery);
        }
        let peer = self
            .peer
            .authenticated_generation()
            .ok_or(StartError::NoPeer)?;
        self.history_peer = Some(peer);
        self.start_error = None;
        Ok(Directive::None)
    }

    fn revoke_history(&mut self, now_us: u64) {
        self.history_record = None;
        if let Some(peer) = self.history_peer.take() {
            self.peer.revoke_history(peer, now_us);
        }
    }

    /// Service at most one claimed history demand. Authorization belongs to the
    /// local owner, and the idle batch buffer is reused for a validated record
    /// throughout its acknowledged chunks. Recording revokes this permission
    /// before taking that buffer again.
    pub fn serve_history(&mut self, demand: HistoryDemand, now_us: u64) -> Result<(), PeerError>
    where
        T: runtime::RuntimePeer,
    {
        self.tick(now_us);
        if self.peer.authenticated_generation() != Some(demand.peer) {
            return Err(PeerError::Closed);
        }
        let reply = if self.history_peer != Some(demand.peer) || !matches!(self.state, State::Idle)
        {
            Err(HistoryStatus::Unavailable)
        } else {
            let record = match self
                .history_record
                .filter(|record| record.cursor == demand.cursor)
            {
                Some(record) => Ok(record),
                None => {
                    self.history_record = None;
                    let record = self
                        .history
                        .read(demand.cursor, self.batch)
                        .map_err(history_status);
                    if let Ok(record) = record {
                        self.history_record = Some(record);
                    }
                    record
                }
            };
            match record {
                Ok(record) if (demand.offset as usize) < record.len => {
                    Ok((record, &self.batch[..record.len]))
                }
                Ok(_) => Err(HistoryStatus::InvalidOffset),
                Err(status) => Err(status),
            }
        };
        self.peer.offer_history(demand, reply, now_us)
    }

    fn start(&mut self, mode: Mode, now_us: u64) -> Result<Directive, StartError> {
        if !matches!(self.state, State::Idle) {
            return Err(StartError::Busy);
        }
        if !self.armed {
            return Err(StartError::Unarmed);
        }
        if !self.power_allowed {
            return Err(StartError::LowBattery);
        }
        let remaining = self
            .history
            .remaining_records()
            .map_err(StartError::Storage)?
            .ok_or(StartError::PreserveRequired)?;
        // Reserve one audio record and the separate clip terminal event.
        if remaining < 2 {
            return Err(StartError::Full);
        }
        let clip_id = self
            .history
            .range()
            .map_err(StartError::Storage)?
            .next
            .record_id
            .checked_mul(2)
            .ok_or(StartError::IdExhausted)?;
        let id = SessionId(self.next_session);
        self.next_session = self
            .next_session
            .checked_add(1)
            .ok_or(StartError::IdExhausted)?;
        self.revoke_history(now_us);
        self.last = None;
        self.state = State::Active(Active {
            id,
            clip_id,
            mode,
            phase: Phase::Acquiring,
            live: if mode == Mode::PushToTalk {
                Live::Deferred
            } else {
                Live::Off(LiveOutcome::LocalOnly)
            },
            progress: Progress::default(),
            remaining_records: remaining,
            batch_blocks: 0,
            first_timestamp_us: 0,
            last_timestamp_us: None,
            first_unavailable: None,
            fault: None,
            storage_failure: None,
        });
        Ok(Directive::Open(id))
    }

    fn request_stop(&mut self, why: EndReason, now_us: u64) -> Directive {
        let State::Active(active) = &mut self.state else {
            return Directive::None;
        };
        stop(active, &mut self.peer, why, now_us)
    }

    /// A source failed to report further progress within the owner deadline.
    pub fn capture_timeout(&mut self, id: SessionId, now_us: u64) -> Directive {
        if let State::Active(active) = &mut self.state {
            if id == active.id {
                active.fault.get_or_insert(Fault::CaptureTimeout);
                active
                    .first_unavailable
                    .get_or_insert(active.progress.accepted_samples);
                return self.request_stop(EndReason::CaptureFailed, now_us);
            }
        }
        Directive::None
    }

    /// A previously admitted live frame expired in the transport. Keep the
    /// local clip and discard the partial command.
    pub fn live_lost(&mut self, command: Command, now_us: u64) {
        match &mut self.state {
            State::Active(active) if matches!(active.live, Live::Command(current) if current == command) =>
            {
                active
                    .live
                    .abandon(&mut self.peer, PendingReason::StaleAudio, now_us);
            }
            State::Waiting(waiting) if waiting.command == command => {
                self.cancel_waiting(PendingReason::StaleAudio, now_us);
            }
            _ => {}
        }
    }

    pub fn block(&mut self, id: SessionId, block: &OrderedBlock, now_us: u64) -> BlockResult {
        let State::Active(active) = &mut self.state else {
            return ignored();
        };
        if id != active.id {
            return ignored();
        }
        if matches!(active.phase, Phase::Finishing(why) if !matches!(why, EndReason::Finished | EndReason::LowBattery))
        {
            active
                .first_unavailable
                .get_or_insert(active.progress.accepted_samples);
            return ignored();
        }
        let expected = active.progress.accepted_samples;
        if block.first_sample != expected
            || expected.checked_add(SAMPLES_PER_BLOCK as u64).is_none()
        {
            active.first_unavailable.get_or_insert(expected);
            active.fault.get_or_insert(Fault::Discontinuous {
                expected,
                actual: block.first_sample,
            });
            return BlockResult {
                admitted: false,
                directive: stop(active, &mut self.peer, EndReason::CaptureFailed, now_us),
            };
        }
        if active
            .last_timestamp_us
            .is_some_and(|previous| block.timestamp_us < previous)
        {
            active.first_unavailable.get_or_insert(expected);
            active.fault.get_or_insert(Fault::Timestamp);
            return BlockResult {
                admitted: false,
                directive: stop(active, &mut self.peer, EndReason::CaptureFailed, now_us),
            };
        }
        if active.remaining_records < 2 {
            active.first_unavailable.get_or_insert(expected);
            return BlockResult {
                admitted: false,
                directive: stop(active, &mut self.peer, EndReason::Capacity, now_us),
            };
        }

        if active.phase == Phase::Acquiring {
            active.phase = Phase::Recording;
        }
        let offset = active.batch_blocks * ima_adpcm::BLOCK_BYTES;
        let encoded: &mut [u8; ima_adpcm::BLOCK_BYTES] = (&mut self.batch
            [offset..offset + ima_adpcm::BLOCK_BYTES])
            .try_into()
            .expect("admitted batch capacity");
        ima_adpcm::encode(&block.samples, encoded);
        if active.batch_blocks == 0 {
            active.first_timestamp_us = block.timestamp_us;
        }
        active.batch_blocks += 1;
        active.last_timestamp_us = Some(block.timestamp_us);
        active.progress.accepted_samples += SAMPLES_PER_BLOCK as u64;

        active.live.offer(
            &mut self.peer,
            (active.id, active.clip_id),
            active.phase == Phase::Recording,
            block,
            encoded,
            now_us,
        );
        if active.batch_blocks == self.batch_limit {
            if let Err(fault) = commit_batch(&mut self.history, self.batch, self.scratch, active) {
                return storage_failed(active, &mut self.peer, fault, true, now_us);
            }
            if active.remaining_records == 1 {
                return BlockResult {
                    admitted: true,
                    directive: stop(active, &mut self.peer, EndReason::Capacity, now_us),
                };
            }
        }
        BlockResult {
            admitted: true,
            directive: Directive::None,
        }
    }

    /// Call only with the actual ordered-session join result, after draining
    /// admitted blocks. Pending means the callback/device still has ownership.
    pub fn capture_joined(&mut self, id: SessionId, result: Result<(), OrderedError>, now_us: u64) {
        let State::Active(current) = &self.state else {
            return;
        };
        if id != current.id || result == Err(OrderedError::Pending) {
            return;
        }
        let State::Active(mut active) = std::mem::replace(&mut self.state, State::Idle) else {
            unreachable!()
        };
        let mut reason = match active.phase {
            Phase::Finishing(reason) => reason,
            _ => {
                if result.is_ok() {
                    active.fault.get_or_insert(Fault::UnexpectedEnd);
                }
                EndReason::CaptureFailed
            }
        };
        if let Err(error) = result {
            active.fault.get_or_insert(Fault::Capture(error));
            if let OrderedError::Interrupted { fault, .. } = error {
                let missing = match fault {
                    OrderedFault::Capture { next_sample, .. } => next_sample,
                    OrderedFault::Discontinuity { expected, .. } => expected,
                    OrderedFault::Delivery { first_sample, .. } => first_sample,
                };
                active.first_unavailable.get_or_insert(missing);
            }
            if reason == EndReason::Finished {
                reason = EndReason::CaptureFailed;
            }
        }

        // Cancel deliberately omits the uncommitted staging batch; previously
        // durable audio remains a retained partial clip.
        if reason == EndReason::Cancelled && active.batch_blocks != 0 {
            active.first_unavailable = Some(
                active
                    .first_unavailable
                    .map_or(active.progress.committed_samples, |missing| {
                        missing.min(active.progress.committed_samples)
                    }),
            );
            active.batch_blocks = 0;
        }
        if reason != EndReason::StorageFailed && active.batch_blocks != 0 {
            if let Err(fault) =
                commit_batch(&mut self.history, self.batch, self.scratch, &mut active)
            {
                active.storage_failure.get_or_insert(fault);
                reason = EndReason::StorageFailed;
            }
        }
        if reason != EndReason::Finished {
            active
                .live
                .abandon(&mut self.peer, PendingReason::Interrupted, now_us);
        }

        let end = ClipEnd {
            reason,
            committed_samples: active.progress.committed_samples,
            first_unavailable_sample: active
                .first_unavailable
                .filter(|&missing| missing >= active.progress.committed_samples),
        };
        let terminal = if end.committed_samples != 0 && reason != EndReason::StorageFailed {
            match commit(
                &mut self.history,
                record::end_meta(active.clip_id, now_us),
                &end.encode(),
                self.scratch,
            ) {
                Ok(cursor) => Some(cursor),
                Err(fault) => {
                    active.storage_failure.get_or_insert(fault);
                    active
                        .live
                        .abandon(&mut self.peer, PendingReason::Interrupted, now_us);
                    None
                }
            }
        } else {
            None
        };

        let mut done = Completion {
            clip_id: active.clip_id,
            end,
            terminal,
            live: LiveOutcome::Pending(PendingReason::Interrupted),
            accepted_samples: active.progress.accepted_samples,
            fault: active.fault,
            storage_failure: active.storage_failure,
        };
        if reason == EndReason::Finished && terminal.is_some() {
            if let Some(deadline_us) = now_us.checked_add(REPLY_TIMEOUT_US) {
                if let Some(command) =
                    active
                        .live
                        .finish(&mut self.peer, end.committed_samples, now_us)
                {
                    self.state = State::Waiting(Waiting {
                        command,
                        deadline_us,
                        done,
                    });
                    return;
                }
            } else {
                active
                    .live
                    .abandon(&mut self.peer, PendingReason::ReplyTimeout, now_us);
            }
        } else {
            active
                .live
                .abandon(&mut self.peer, PendingReason::Interrupted, now_us);
        }
        done.live = active.live.outcome();
        self.last = Some(done);
    }

    pub fn reply(&mut self, command: Command, reply: Reply, now_us: u64) -> bool {
        self.tick(now_us);
        let State::Waiting(waiting) = &self.state else {
            return false;
        };
        if waiting.command != command || self.peer.authenticated_generation() != Some(command.peer)
        {
            return false;
        }
        let mut done = waiting.done;
        done.live = LiveOutcome::Replied(reply);
        self.last = Some(done);
        self.state = State::Idle;
        true
    }

    /// Service peer-generation changes and response deadlines from the
    /// existing application wait point. No polling task is needed.
    pub fn tick(&mut self, now_us: u64) {
        if self
            .history_peer
            .is_some_and(|peer| self.peer.authenticated_generation() != Some(peer))
        {
            self.revoke_history(now_us);
        }
        match &mut self.state {
            State::Waiting(waiting) => {
                if self.peer.authenticated_generation() != Some(waiting.command.peer) {
                    self.cancel_waiting(PendingReason::PeerChanged, now_us);
                } else if now_us >= waiting.deadline_us {
                    self.cancel_waiting(PendingReason::ReplyTimeout, now_us);
                }
            }
            State::Active(active) => {
                active.live.check_generation(&self.peer);
            }
            State::Idle => {}
        }
    }

    fn cancel_waiting(&mut self, reason: PendingReason, now_us: u64) {
        if let State::Waiting(waiting) = &self.state {
            if self.peer.authenticated_generation() == Some(waiting.command.peer) {
                self.peer.abort(waiting.command, now_us);
            }
            let mut done = waiting.done;
            done.live = LiveOutcome::Pending(reason);
            self.last = Some(done);
            self.state = State::Idle;
        }
    }

    /// The application execution owner services the actual authenticated
    /// transport here, outside the microphone callback.
    pub fn peer_mut(&mut self) -> &mut T {
        &mut self.peer
    }

    /// Use after capture retirement; the caller owns the hardware session.
    pub fn into_parts(self) -> (History<P>, T) {
        (self.history, self.peer)
    }
}

fn history_status(error: recording::Error) -> HistoryStatus {
    match error {
        recording::Error::Expired => HistoryStatus::Expired,
        recording::Error::NotCommitted => HistoryStatus::NotCommitted,
        recording::Error::Incomplete => HistoryStatus::Incomplete,
        recording::Error::Corrupt => HistoryStatus::Corrupt,
        recording::Error::AmbiguousIdentity => HistoryStatus::AmbiguousIdentity,
        recording::Error::WrongHistory => HistoryStatus::WrongHistory,
        _ => HistoryStatus::Unavailable,
    }
}

fn ignored() -> BlockResult {
    BlockResult {
        admitted: false,
        directive: Directive::None,
    }
}

fn stop(
    active: &mut Active,
    peer: &mut impl AssistantPeer,
    why: EndReason,
    now_us: u64,
) -> Directive {
    let already = matches!(active.phase, Phase::Finishing(_));
    // A cancellation or lost feedback may race a normal drain. It must
    // revoke tail admission. Preserve a prior storage failure.
    if !already
        || (why != EndReason::Finished
            && matches!(
                active.phase,
                Phase::Finishing(EndReason::Finished | EndReason::LowBattery)
            ))
        || why == EndReason::StorageFailed
        || (why == EndReason::Cancelled
            && active.phase != Phase::Finishing(EndReason::StorageFailed))
    {
        active.phase = Phase::Finishing(why);
    }
    if why != EndReason::Finished {
        active
            .live
            .abandon(peer, PendingReason::Interrupted, now_us);
    }
    if already {
        Directive::None
    } else {
        Directive::Stop(active.id)
    }
}

fn storage_failed(
    active: &mut Active,
    peer: &mut impl AssistantPeer,
    fault: StorageFailure,
    admitted: bool,
    now_us: u64,
) -> BlockResult {
    active.storage_failure.get_or_insert(fault);
    let directive = stop(active, peer, EndReason::StorageFailed, now_us);
    BlockResult {
        admitted,
        directive,
    }
}

fn commit<P: Partition>(
    history: &mut History<P>,
    meta: RecordMeta,
    bytes: &[u8],
    scratch: &mut [u8],
) -> Result<Cursor, StorageFailure> {
    let attempted = history
        .range()
        .map_err(|error| StorageFailure {
            attempted: None,
            error,
        })?
        .next;
    history
        .commit(meta, bytes, scratch)
        .map_err(|error| StorageFailure {
            attempted: Some(attempted),
            error,
        })
}

fn commit_batch<P: Partition>(
    history: &mut History<P>,
    batch: &[u8],
    scratch: &mut [u8],
    active: &mut Active,
) -> Result<(), StorageFailure> {
    let meta = record::audio_meta(
        active.clip_id,
        active.progress.committed_samples,
        active.batch_blocks,
        active.first_timestamp_us,
    );
    let len = active.batch_blocks * ima_adpcm::BLOCK_BYTES;
    commit(history, meta, &batch[..len], scratch)?;
    active.progress.committed_samples += u64::from(meta.sample_count);
    active.remaining_records -= 1;
    active.batch_blocks = 0;
    Ok(())
}
