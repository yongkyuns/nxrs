//! Product command framing over the shared authenticated BLE transfer.
use crate::{
    record,
    runtime::{PeerTurn, RuntimePeer},
    AssistantPeer, Command, PeerError, Reply, SessionId, LIVE_DEADLINE_US, REPLY_TIMEOUT_US,
};
use audio::{codec::ima_adpcm::BLOCK_BYTES, SAMPLES_PER_BLOCK};
use connectivity::ble::{
    transfer::{HistoryDemand, HistoryStatus, OfferError, Transfer},
    Listener, Pairing,
};
use recording::{Record, RecordMeta};
use std::{
    num::NonZeroU32,
    time::{Duration, Instant},
};

// Existing BLE operation budget for negotiation, non-notifying links and
// pending native/TLS work with no proven readiness-only wait.
const ACTIVE_RETRY: Duration = Duration::from_millis(15);
const VERSION: u8 = 1;
const BEGIN: u8 = 1;
const FINISH: u8 = 2;
const ABORT: u8 = 3;
const REPLY: u8 = 4;
const HEADER: usize = 22;

fn header(kind: u8, command: Command) -> [u8; HEADER] {
    let mut bytes = [0; HEADER];
    bytes[0] = VERSION;
    bytes[1] = kind;
    bytes[2..6].copy_from_slice(&command.peer.get().to_le_bytes());
    bytes[6..14].copy_from_slice(&command.session.get().to_le_bytes());
    bytes[14..22].copy_from_slice(&command.clip_id.to_le_bytes());
    bytes
}

fn finish_bytes(command: Command, samples: u64) -> [u8; HEADER + 8] {
    let mut bytes = [0; HEADER + 8];
    bytes[..HEADER].copy_from_slice(&header(FINISH, command));
    bytes[HEADER..].copy_from_slice(&samples.to_le_bytes());
    bytes
}

fn decode_reply(bytes: &[u8]) -> Option<(Command, Reply)> {
    if bytes.len() != HEADER + 9 || bytes[..2] != [VERSION, REPLY] {
        return None;
    }
    let peer = NonZeroU32::new(u32::from_le_bytes(bytes[2..6].try_into().ok()?))?;
    let session = u64::from_le_bytes(bytes[6..14].try_into().ok()?);
    let clip_id = u64::from_le_bytes(bytes[14..22].try_into().ok()?);
    if session == 0 || clip_id == 0 {
        return None;
    }
    let value = u64::from_le_bytes(bytes[23..].try_into().ok()?);
    let reply = match bytes[22] {
        1 => Reply::Note(value),
        2 => Reply::Timer(value),
        3 => Reply::Reminder(value),
        _ => return None,
    };
    Some((
        Command {
            peer,
            session: SessionId(session),
            clip_id,
        },
        reply,
    ))
}

fn error(error: OfferError) -> PeerError {
    match error {
        OfferError::Busy => PeerError::Full,
        OfferError::StalePeer | OfferError::Expired => PeerError::Closed,
        _ => PeerError::Io,
    }
}

#[derive(Clone, Copy)]
enum Stage {
    Recording,
    FinishPending { samples: u64, deadline_us: u64 },
    AwaitReply { deadline_us: u64 },
}

impl Stage {
    fn deadline(self) -> Option<u64> {
        match self {
            Stage::Recording => None,
            Stage::FinishPending { deadline_us, .. } | Stage::AwaitReply { deadline_us } => {
                Some(deadline_us)
            }
        }
    }
}

#[derive(Clone, Copy)]
struct InFlight {
    command: Command,
    next_sample: u64,
    stage: Stage,
    partial_before_finish: bool,
}

/// Own exactly one existing Pairing and Transfer in the product owner loop.
/// Only local Voice actions can open a command. A finish waits behind all
/// admitted live bytes, even when history or another control occupies TLS.
pub struct BleAssistant<'a, L: Listener, F = fn() -> Result<Pairing<'a, L>, PeerError>> {
    pairing: Pairing<'a, L>,
    transfer: Transfer,
    current: Option<InFlight>,
    wake_us: Option<u64>,
    expired: bool,
    reopen: Option<F>,
}

impl<'a, L: Listener> BleAssistant<'a, L> {
    pub fn new(pairing: Pairing<'a, L>) -> Self {
        Self::from_pairing(pairing, None)
    }
}

impl<'a, L: Listener, F> BleAssistant<'a, L, F> {
    /// Reload commissioned custody and reopen a fresh listener only when
    /// explicitly requested after expiry. The opener retains no lease key.
    pub fn renewable(pairing: Pairing<'a, L>, reopen: F) -> Self
    where
        F: FnMut() -> Result<Pairing<'a, L>, PeerError>,
    {
        Self::from_pairing(pairing, Some(reopen))
    }

    fn from_pairing(pairing: Pairing<'a, L>, reopen: Option<F>) -> Self {
        Self {
            pairing,
            transfer: Transfer::default(),
            current: None,
            wake_us: Some(audio::monotonic_us()),
            expired: false,
            reopen,
        }
    }

    fn check(&self, command: Command) -> Result<(), PeerError> {
        if self.pairing.authenticated_peer() != Some(command.peer)
            || self.transfer.peer() != Some(command.peer)
        {
            Err(PeerError::Closed)
        } else {
            Ok(())
        }
    }

    fn wake(&mut self, now_us: u64) {
        self.wake_us = Some(now_us);
    }

    fn retire(&mut self, peer: NonZeroU32, now_us: u64) {
        let _ = self.transfer.retire(&mut self.pairing, peer);
        self.current = None;
        self.wake(now_us);
    }

    fn offer_finish(&mut self, now: Instant, now_us: u64) -> bool {
        let Some(InFlight {
            command,
            stage:
                Stage::FinishPending {
                    samples,
                    deadline_us,
                },
            ..
        }) = self.current
        else {
            return false;
        };
        if now_us >= deadline_us {
            self.abort(command, now_us);
            return true;
        }
        if self.transfer.live_pending() || self.transfer.control_pending() {
            return false;
        }
        if self.check(command).is_err()
            || self
                .transfer
                .offer_control(command.peer, &finish_bytes(command, samples), now)
                .is_err()
        {
            self.retire(command.peer, now_us);
            return true;
        }
        if let Some(active) = &mut self.current {
            active.stage = Stage::AwaitReply { deadline_us };
        }
        true
    }

    fn schedule(&mut self, now: Instant, now_us: u64, progressed: bool) {
        if self.expired {
            self.wake_us = None;
            return;
        }
        if progressed {
            self.wake(now_us);
            return;
        }
        let poll = now + ACTIVE_RETRY;
        let transport = if self.pairing.active() {
            let input_wait = self
                .pairing
                .connection()
                .and_then(|connection| connection.read_wait_until());
            if self.pairing.notifying() {
                let retry = self.pairing.notification_retry_at(poll).map(|retry| {
                    if retry <= now {
                        poll
                    } else {
                        retry
                    }
                });
                input_wait.map_or(Some(poll), |deadline| {
                    Some(retry.map_or(deadline, |retry| retry.min(deadline)))
                })
            } else {
                Some(poll)
            }
        } else {
            self.pairing
                .idle_retry_at()
                .map(|retry| if retry <= now { poll } else { retry })
        };
        let instant = [
            Some(self.pairing.expires()),
            self.transfer.next_deadline(),
            transport,
        ]
        .into_iter()
        .flatten()
        .min();
        let instant_us = instant.map(|deadline| {
            now_us.saturating_add(
                deadline
                    .saturating_duration_since(now)
                    .as_micros()
                    .min(u128::from(u64::MAX)) as u64,
            )
        });
        self.wake_us = instant_us
            .into_iter()
            .chain(self.current.and_then(|active| active.stage.deadline()))
            .min();
    }
}

impl<L: Listener, F> AssistantPeer for BleAssistant<'_, L, F> {
    fn authenticated_generation(&self) -> Option<NonZeroU32> {
        self.pairing.authenticated_peer()
    }

    fn begin(&mut self, command: Command, now_us: u64) -> Result<(), PeerError> {
        self.check(command)?;
        if self.current.is_some() {
            return Err(PeerError::Full);
        }
        if command.session.get() == 0 || command.clip_id == 0 {
            return Err(PeerError::Io);
        }
        self.transfer
            .offer_control(command.peer, &header(BEGIN, command), Instant::now())
            .map_err(error)?;
        self.current = Some(InFlight {
            command,
            next_sample: 0,
            stage: Stage::Recording,
            partial_before_finish: false,
        });
        self.wake(now_us);
        Ok(())
    }

    fn offer(
        &mut self,
        command: Command,
        meta: RecordMeta,
        encoded: &[u8; BLOCK_BYTES],
        deadline_us: u64,
        now_us: u64,
    ) -> Result<(), PeerError> {
        self.check(command)?;
        let Some(active) = &mut self.current else {
            return Err(PeerError::Closed);
        };
        if active.command != command || !matches!(active.stage, Stage::Recording) {
            return Err(PeerError::Closed);
        }
        if meta != record::audio_meta(command.clip_id, active.next_sample, 1, meta.timestamp_us) {
            return Err(PeerError::Io);
        }
        let next = active
            .next_sample
            .checked_add(SAMPLES_PER_BLOCK as u64)
            .ok_or(PeerError::Io)?;
        let now = Instant::now();
        let actual_us = audio::monotonic_us().max(now_us);
        if meta.timestamp_us > actual_us
            || meta
                .timestamp_us
                .checked_add(LIVE_DEADLINE_US)
                .is_none_or(|fresh_until| deadline_us > fresh_until)
        {
            return Err(PeerError::Io);
        }
        let remaining = deadline_us
            .checked_sub(actual_us)
            .filter(|&remaining| remaining != 0)
            .ok_or(PeerError::Closed)?;
        let deadline = now
            .checked_add(Duration::from_micros(remaining))
            .ok_or(PeerError::Closed)?;
        self.transfer
            .offer_live(command.peer, meta, encoded, deadline, now)
            .map_err(error)?;
        active.next_sample = next;
        self.wake(now_us);
        Ok(())
    }

    fn finish(&mut self, command: Command, samples: u64, now_us: u64) -> Result<(), PeerError> {
        self.check(command)?;
        let Some(active) = &mut self.current else {
            return Err(PeerError::Closed);
        };
        if active.command != command || !matches!(active.stage, Stage::Recording) {
            return Err(PeerError::Closed);
        }
        if samples == 0 || active.next_sample != samples {
            return Err(PeerError::Io);
        }
        let deadline_us = now_us
            .checked_add(REPLY_TIMEOUT_US)
            .ok_or(PeerError::Closed)?;
        active.stage = Stage::FinishPending {
            samples,
            deadline_us,
        };
        self.wake(now_us);
        Ok(())
    }

    fn abort(&mut self, command: Command, now_us: u64) {
        if !self.current.is_some_and(|active| active.command == command) {
            return;
        }
        self.current = None;
        if self.check(command).is_err() {
            return;
        }
        // Preserve TLS frame integrity. If older bytes cannot safely precede
        // a best-effort abort, retire instead of sending a partial command.
        if self.transfer.live_pending()
            || self.transfer.control_pending()
            || self
                .transfer
                .offer_control(command.peer, &header(ABORT, command), Instant::now())
                .is_err()
        {
            self.retire(command.peer, now_us);
        } else {
            self.wake(now_us);
        }
    }

    fn revoke_history(&mut self, peer: NonZeroU32, now_us: u64) {
        if self.pairing.authenticated_peer() == Some(peer)
            && self.transfer.peer() == Some(peer)
            && self.transfer.history_pending()
        {
            self.retire(peer, now_us);
        }
    }
}

impl<'a, L: Listener, F: FnMut() -> Result<Pairing<'a, L>, PeerError>> RuntimePeer
    for BleAssistant<'a, L, F>
{
    fn rearm(&mut self, now_us: u64) -> Result<(), PeerError> {
        let now = Instant::now();
        if !self.pairing.expire(now) {
            return Ok(());
        }
        // The old listener and connection are already gone. Drive the
        // existing retirement path once to clear every old transfer lane.
        let _ = self.transfer.service(&mut self.pairing, now);
        self.current = None;
        self.expired = true;
        self.wake_us = None;
        let reopen = self.reopen.as_mut().ok_or(PeerError::Closed)?;
        self.pairing = reopen()?;
        self.expired = false;
        self.wake(now_us.max(audio::monotonic_us()));
        Ok(())
    }

    fn service(&mut self, now_us: u64) -> PeerTurn {
        if self.expired {
            return PeerTurn::default();
        }
        let now = Instant::now();
        let now_us = now_us.max(audio::monotonic_us());
        let _ = self.pairing.take_ready();
        if let Some(active) = self.current {
            if self.check(active.command).is_err() {
                self.current = None;
            } else if active
                .stage
                .deadline()
                .is_some_and(|deadline| now_us >= deadline)
            {
                self.abort(active.command, now_us);
            }
        }
        let mut turn = PeerTurn::default();
        let finish_pending = self
            .current
            .is_some_and(|active| matches!(active.stage, Stage::AwaitReply { .. }))
            && self.transfer.control_pending();
        let result = self.transfer.service(&mut self.pairing, now);
        if now >= self.pairing.expires() {
            self.current = None;
            self.expired = true;
            self.wake_us = None;
            return PeerTurn::default();
        }
        let now_us = audio::monotonic_us().max(now_us);
        let mut progressed = false;
        if let Ok(wire) = result {
            progressed = wire.progressed;
            // A fragmented pre-Finish reply can retain its header/body while
            // TLS flushes the control. Exclude exactly that incoming frame,
            // regardless of whether it completes as Control, Resume or ACK.
            let reject_partial = self.current.as_mut().is_some_and(|active| {
                if finish_pending && !self.transfer.control_pending() {
                    active.partial_before_finish = self.transfer.incoming_pending();
                }
                let reject = active.partial_before_finish;
                if !self.transfer.incoming_pending() {
                    active.partial_before_finish = false;
                }
                reject
            });
            if let Some(active) = self.current {
                if self.check(active.command).is_err() {
                    self.current = None;
                } else if active
                    .stage
                    .deadline()
                    .is_some_and(|deadline| now_us >= deadline)
                {
                    self.abort(active.command, now_us);
                    progressed = true;
                } else if wire.expired_live.is_some_and(|lost| {
                    lost.peer == active.command.peer && lost.stream_id == active.command.clip_id
                }) {
                    turn.live_lost = Some(active.command);
                    self.abort(active.command, now_us);
                    progressed = true;
                } else if let Some(control) = wire.control {
                    if matches!(active.stage, Stage::AwaitReply { deadline_us } if now_us < deadline_us)
                        && !self.transfer.control_pending()
                        && !reject_partial
                        && control.peer == active.command.peer
                    {
                        if let Some((command, reply)) = decode_reply(control.payload())
                            .filter(|(command, _)| *command == active.command)
                        {
                            self.current = None;
                            turn.reply = Some((command, reply));
                        }
                    }
                }
            }
            turn.history = self
                .transfer
                .take_history_request()
                .filter(|demand| self.pairing.authenticated_peer() == Some(demand.peer));
            progressed |= self.offer_finish(Instant::now(), audio::monotonic_us());
        } else {
            self.current = None;
        }
        self.schedule(Instant::now(), audio::monotonic_us(), progressed);
        turn
    }

    fn offer_history(
        &mut self,
        demand: HistoryDemand,
        reply: Result<(Record, &[u8]), HistoryStatus>,
        now_us: u64,
    ) -> Result<(), PeerError> {
        if self.pairing.authenticated_peer() != Some(demand.peer)
            || self.transfer.peer() != Some(demand.peer)
        {
            return Err(PeerError::Closed);
        }
        let result = match reply {
            Ok((record, bytes)) => self.transfer.offer_history(demand, record, bytes),
            Err(status) => self.transfer.offer_history_status(demand, status),
        };
        if result.is_err() {
            self.retire(demand.peer, now_us);
        } else {
            self.wake(now_us);
        }
        result.map_err(error)
    }

    fn next_deadline_us(&self) -> Option<u64> {
        self.wake_us
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn product_control_has_fixed_little_endian_lifetimes_and_reply_shape() {
        let command = Command {
            peer: NonZeroU32::new(0x0403_0201).unwrap(),
            session: SessionId(0x1716_1514_1312_1110),
            clip_id: 0x2726_2524_2322_2120,
        };
        let expected = [
            1, 1, 1, 2, 3, 4, 16, 17, 18, 19, 20, 21, 22, 23, 32, 33, 34, 35, 36, 37, 38, 39,
        ];
        assert_eq!(header(BEGIN, command), expected);
        assert_eq!(
            &finish_bytes(command, 512)[HEADER..],
            &[0, 2, 0, 0, 0, 0, 0, 0]
        );
        let mut abort = expected;
        abort[1] = 3;
        assert_eq!(header(ABORT, command), abort);
        let mut reply = [0; HEADER + 9];
        reply[..HEADER].copy_from_slice(&expected);
        reply[1] = REPLY;
        reply[22] = 2;
        reply[23] = 9;
        assert_eq!(decode_reply(&reply), Some((command, Reply::Timer(9))));
        assert_eq!(decode_reply(&reply[..reply.len() - 1]), None);
        reply[22] = 0;
        assert_eq!(decode_reply(&reply), None);
        reply[22] = 2;
        reply[2..6].fill(0);
        assert_eq!(decode_reply(&reply), None);
    }
}
