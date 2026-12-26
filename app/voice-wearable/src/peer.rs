//! Product-side lifetime and bounded assistant command admission.
use crate::{record, SessionId};
use audio::{codec::ima_adpcm, OrderedBlock};
use recording::RecordMeta;
use std::num::NonZeroU32;

pub const LIVE_DEADLINE_US: u64 = 100_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Command {
    pub peer: NonZeroU32,
    pub session: SessionId,
    pub clip_id: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PeerError {
    Full,
    Closed,
    Io,
}

/// Transport admission at the authenticated connection boundary. The actual
/// adapter obtains generation from connectivity::ble::Pairing and rechecks
/// it at every offer. All operations return promptly. Incomplete commands
/// (no finish) expire at the peer; an abort is a best-effort cancellation.
pub trait AssistantPeer {
    fn authenticated_generation(&self) -> Option<NonZeroU32>;
    fn begin(&mut self, command: Command, now_us: u64) -> Result<(), PeerError>;
    fn offer(
        &mut self,
        command: Command,
        meta: RecordMeta,
        encoded: &[u8; ima_adpcm::BLOCK_BYTES],
        deadline_us: u64,
        now_us: u64,
    ) -> Result<(), PeerError>;
    fn finish(&mut self, command: Command, samples: u64, now_us: u64) -> Result<(), PeerError>;
    fn abort(&mut self, command: Command, now_us: u64);
    /// Revoke any outstanding archive transfer for this authenticated lifetime.
    fn revoke_history(&mut self, peer: NonZeroU32, now_us: u64);
}

// A missing commissioned transport is the ordinary offline state. Local
// capture and history use the same owner; there is no fabricated peer.
impl<T: AssistantPeer> AssistantPeer for Option<T> {
    fn authenticated_generation(&self) -> Option<NonZeroU32> {
        self.as_ref()?.authenticated_generation()
    }

    fn begin(&mut self, command: Command, now_us: u64) -> Result<(), PeerError> {
        self.as_mut()
            .ok_or(PeerError::Closed)?
            .begin(command, now_us)
    }

    fn offer(
        &mut self,
        command: Command,
        meta: RecordMeta,
        encoded: &[u8; ima_adpcm::BLOCK_BYTES],
        deadline_us: u64,
        now_us: u64,
    ) -> Result<(), PeerError> {
        self.as_mut()
            .ok_or(PeerError::Closed)?
            .offer(command, meta, encoded, deadline_us, now_us)
    }

    fn finish(&mut self, command: Command, samples: u64, now_us: u64) -> Result<(), PeerError> {
        self.as_mut()
            .ok_or(PeerError::Closed)?
            .finish(command, samples, now_us)
    }

    fn abort(&mut self, command: Command, now_us: u64) {
        if let Some(peer) = self {
            peer.abort(command, now_us);
        }
    }

    fn revoke_history(&mut self, generation: NonZeroU32, now_us: u64) {
        if let Some(peer) = self {
            peer.revoke_history(generation, now_us);
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reply {
    Note(u64),
    Timer(u64),
    Reminder(u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PendingReason {
    NoPeer,
    PeerChanged,
    Peer(PeerError),
    StaleAudio,
    ReplyTimeout,
    Interrupted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LiveOutcome {
    LocalOnly,
    Pending(PendingReason),
    Replied(Reply),
}

pub(super) enum Live {
    Deferred,
    Command(Command),
    Off(LiveOutcome),
}

impl Live {
    pub(super) fn check_generation(&mut self, peer: &impl AssistantPeer) {
        if matches!(self, Self::Command(command) if peer.authenticated_generation() != Some(command.peer))
        {
            *self = Self::Off(LiveOutcome::Pending(PendingReason::PeerChanged));
        }
    }

    pub(super) fn abandon(
        &mut self,
        peer: &mut impl AssistantPeer,
        reason: PendingReason,
        now_us: u64,
    ) {
        if let Self::Command(command) = *self {
            if peer.authenticated_generation() == Some(command.peer) {
                peer.abort(command, now_us);
            }
        }
        if !matches!(self, Self::Off(_)) {
            *self = Self::Off(LiveOutcome::Pending(reason));
        }
    }

    pub(super) fn offer(
        &mut self,
        peer: &mut impl AssistantPeer,
        clip: (SessionId, u64),
        recording: bool,
        block: &OrderedBlock,
        encoded: &[u8; ima_adpcm::BLOCK_BYTES],
        now_us: u64,
    ) {
        let (session, clip_id) = clip;
        if matches!(self, Self::Off(_)) {
            return;
        }
        let Some(deadline_us) = block
            .timestamp_us
            .checked_add(LIVE_DEADLINE_US)
            .filter(|deadline| *deadline > now_us)
        else {
            self.abandon(peer, PendingReason::StaleAudio, now_us);
            return;
        };
        if matches!(self, Self::Deferred) {
            if !recording {
                self.abandon(peer, PendingReason::Interrupted, now_us);
                return;
            }
            let Some(generation) = peer.authenticated_generation() else {
                *self = Self::Off(LiveOutcome::Pending(PendingReason::NoPeer));
                return;
            };
            let command = Command {
                peer: generation,
                session,
                clip_id,
            };
            match peer.begin(command, now_us) {
                Ok(()) => *self = Self::Command(command),
                Err(error) => {
                    *self = Self::Off(LiveOutcome::Pending(PendingReason::Peer(error)));
                    return;
                }
            }
        }
        self.check_generation(peer);
        let Self::Command(command) = *self else {
            return;
        };
        let meta = record::audio_meta(clip_id, block.first_sample, 1, block.timestamp_us);
        if let Err(error) = peer.offer(command, meta, encoded, deadline_us, now_us) {
            self.abandon(peer, PendingReason::Peer(error), now_us);
        }
    }

    pub(super) fn finish(
        &mut self,
        peer: &mut impl AssistantPeer,
        samples: u64,
        now_us: u64,
    ) -> Option<Command> {
        self.check_generation(peer);
        let Self::Command(command) = *self else {
            return None;
        };
        match peer.finish(command, samples, now_us) {
            Ok(()) => Some(command),
            Err(error) => {
                self.abandon(peer, PendingReason::Peer(error), now_us);
                None
            }
        }
    }

    pub(super) fn outcome(&self) -> LiveOutcome {
        match self {
            Self::Off(outcome) => *outcome,
            _ => LiveOutcome::Pending(PendingReason::Interrupted),
        }
    }
}
