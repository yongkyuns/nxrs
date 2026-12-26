//! Deterministic product scenarios using real IMA and recording history.
use audio::{codec::ima_adpcm::BLOCK_BYTES, DeviceError, OrderedBlock, OrderedError, OrderedFault};
use connectivity::ble::transfer::{HistoryDemand, HistoryStatus};
use flash::{Error as FlashError, Geometry, Partition};
use recording::{Cursor, Gap, History, Record, RecordMeta, Retention};
use std::{cell::Cell, num::NonZeroU32, rc::Rc};
use voice_wearable::*;

const ERASE: usize = 1024;
const UNIT: usize = 32;
const HISTORY: u64 = 99;

struct Nor {
    bytes: Vec<u8>,
    fail_erase: bool,
    reads: Rc<Cell<usize>>,
}

impl Nor {
    fn new(slots: usize) -> Self {
        Self {
            bytes: vec![0xff; slots * ERASE],
            fail_erase: false,
            reads: Rc::default(),
        }
    }
}

impl Partition for Nor {
    fn geometry(&self) -> Geometry {
        Geometry {
            capacity: self.bytes.len() as u32,
            program_size: UNIT as u32,
            erase_size: ERASE as u32,
        }
    }

    fn read(&mut self, offset: u32, output: &mut [u8]) -> Result<(), FlashError> {
        self.reads.set(self.reads.get() + 1);
        let offset = offset as usize;
        output.copy_from_slice(&self.bytes[offset..offset + output.len()]);
        Ok(())
    }

    fn program(&mut self, offset: u32, data: &[u8]) -> Result<(), FlashError> {
        let offset = offset as usize;
        assert!(offset.is_multiple_of(UNIT) && data.len().is_multiple_of(UNIT));
        let target = &mut self.bytes[offset..offset + data.len()];
        assert!(target.iter().zip(data).all(|(old, new)| old & new == *new));
        target.copy_from_slice(data);
        Ok(())
    }

    fn erase(&mut self, offset: u32, length: u32) -> Result<(), FlashError> {
        if self.fail_erase {
            return Err(FlashError::Io);
        }
        let offset = offset as usize;
        assert!(offset.is_multiple_of(ERASE) && length as usize == ERASE);
        self.bytes[offset..offset + ERASE].fill(0xff);
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
struct WireBlock {
    command: Command,
    meta: RecordMeta,
    encoded: [u8; BLOCK_BYTES],
}

#[derive(Debug, PartialEq, Eq)]
struct HistoryReply {
    demand: HistoryDemand,
    result: Result<(Record, Vec<u8>), HistoryStatus>,
}

// Runtime-only transport fixture: one history frame is partially written
// before a local input or shutdown arrives. Any further progress is a failure.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Revocation {
    LocalQueued,
    ShutdownAfterFragment,
    ShutdownInDemand,
}

struct HistoryOrder {
    demand: HistoryDemand,
    revocation: Revocation,
    turn: usize,
    pending: bool,
    fragments: usize,
}

#[derive(Default)]
struct Peer {
    generation: Option<NonZeroU32>,
    fail_offer_at: Option<usize>,
    starts: Vec<Command>,
    frames: Vec<WireBlock>,
    finishes: Vec<(Command, u64)>,
    aborts: Vec<Command>,
    history: Vec<HistoryReply>,
    revocations: Vec<NonZeroU32>,
    runtime_events: Option<voice_wearable::runtime::Events>,
    replied: bool,
    wake_test: Option<(usize, u64)>,
    history_order: Option<HistoryOrder>,
    stop_on_revocation: bool,
}

impl Peer {
    fn connected(generation: u32) -> Self {
        Self {
            generation: NonZeroU32::new(generation),
            ..Self::default()
        }
    }

    fn current(&self, command: Command) {
        assert_eq!(self.generation, Some(command.peer), "stale peer export");
    }
}

impl AssistantPeer for Peer {
    fn authenticated_generation(&self) -> Option<NonZeroU32> {
        self.generation
    }
    fn begin(&mut self, command: Command, _: u64) -> Result<(), PeerError> {
        self.current(command);
        self.starts.push(command);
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
        self.current(command);
        assert!(now_us < deadline_us);
        assert_eq!(deadline_us, meta.timestamp_us + LIVE_DEADLINE_US);
        if self.fail_offer_at == Some(self.frames.len()) {
            return Err(PeerError::Full);
        }
        self.frames.push(WireBlock {
            command,
            meta,
            encoded: *encoded,
        });
        Ok(())
    }
    fn finish(&mut self, command: Command, samples: u64, _: u64) -> Result<(), PeerError> {
        self.current(command);
        self.finishes.push((command, samples));
        Ok(())
    }
    fn abort(&mut self, command: Command, _: u64) {
        self.current(command);
        self.aborts.push(command);
    }
    fn revoke_history(&mut self, peer: NonZeroU32, _: u64) {
        self.revocations.push(peer);
        if self.stop_on_revocation {
            self.runtime_events.as_ref().unwrap().shutdown();
        }
        if let Some(order) = &mut self.history_order {
            assert_eq!(order.demand.peer, peer);
            order.pending = false;
        }
    }
}

impl voice_wearable::runtime::RuntimePeer for Peer {
    fn service(&mut self, now_us: u64) -> voice_wearable::runtime::PeerTurn {
        if let Some(order) = &mut self.history_order {
            let events = self.runtime_events.as_ref().unwrap();
            order.turn += 1;
            return match order.turn {
                1 => {
                    if order.revocation == Revocation::ShutdownInDemand {
                        events.shutdown();
                    }
                    voice_wearable::runtime::PeerTurn {
                        history: Some(order.demand),
                        ..Default::default()
                    }
                }
                2 => {
                    assert!(order.pending);
                    order.fragments += 1;
                    if order.revocation == Revocation::ShutdownAfterFragment {
                        events.shutdown();
                    } else {
                        events.peer_ready();
                        events.local(Input::EndSync).unwrap();
                    }
                    Default::default()
                }
                3 => {
                    assert!(
                        order.revocation == Revocation::LocalQueued,
                        "transport advanced after shutdown"
                    );
                    assert!(!order.pending, "history advanced before local revocation");
                    events.shutdown();
                    Default::default()
                }
                _ => panic!("extra transport progress after exit"),
            };
        }
        if let (Some(events), Some((turn, deadline))) = (&self.runtime_events, &mut self.wake_test)
        {
            *turn += 1;
            if *turn == 2 {
                events.peer_ready();
            }
            if *turn == 3 {
                assert!(now_us < *deadline, "readiness was lost until the deadline");
                events.shutdown();
            }
        }
        if let (Some(events), Some(&(command, samples))) =
            (&self.runtime_events, self.finishes.last())
        {
            assert_eq!(samples, 640);
            assert!(!self.replied);
            self.replied = true;
            events.shutdown();
            return voice_wearable::runtime::PeerTurn {
                reply: Some((command, Reply::Note(5))),
                live_lost: None,
                history: None,
            };
        }
        voice_wearable::runtime::PeerTurn::default()
    }
    fn next_deadline_us(&self) -> Option<u64> {
        if let Some(order) = &self.history_order {
            return (order.turn == 1).then(audio::monotonic_us);
        }
        if let Some((_, deadline)) = self.wake_test {
            return Some(deadline);
        }
        self.finishes
            .last()
            .filter(|_| !self.replied)
            .map(|_| audio::monotonic_us())
    }
    fn offer_history(
        &mut self,
        demand: HistoryDemand,
        reply: Result<(Record, &[u8]), HistoryStatus>,
        _: u64,
    ) -> Result<(), PeerError> {
        assert_eq!(self.generation, Some(demand.peer));
        if let Some(order) = &mut self.history_order {
            assert!(reply.is_ok());
            order.pending = true;
        }
        self.history.push(HistoryReply {
            demand,
            result: reply.map(|(record, bytes)| (record, bytes.to_vec())),
        });
        Ok(())
    }
}

type Product<'a> = Voice<'a, Nor, Peer>;

fn product<'a>(nor: Nor, peer: Peer, batch: &'a mut [u8], scratch: &'a mut [u8]) -> Product<'a> {
    Voice::new(
        History::open(nor, HISTORY, Retention::Preserve).unwrap(),
        peer,
        batch,
        scratch,
    )
    .unwrap()
}

fn arm(voice: &mut Product<'_>) {
    assert_eq!(
        voice.input(Input::PowerAllowed(true), 0),
        Ok(Directive::None)
    );
    assert_eq!(voice.input(Input::Button(false), 0), Ok(Directive::None));
}

fn begin(voice: &mut Product<'_>, input: Input, now_us: u64) -> SessionId {
    let Directive::Open(id) = voice.input(input, now_us).unwrap() else {
        panic!("no capture action")
    };
    assert_eq!(voice.feedback(), Feedback::Acquiring);
    id
}

fn pcm(index: u64, value: i16, time: u64) -> OrderedBlock {
    OrderedBlock {
        first_sample: index * 320,
        timestamp_us: time,
        samples: [value; 320],
    }
}

fn accepted(voice: &mut Product<'_>, id: SessionId, index: u64, value: i16, time: u64) {
    assert_eq!(
        voice.block(id, &pcm(index, value, time), time),
        BlockResult {
            admitted: true,
            directive: Directive::None
        }
    );
}

// Independent oracle: a constant PCM block has its exact initial predictor
// and zero IMA codes. No call into the encoder is used to make expectations.
fn encoded(value: i16) -> [u8; BLOCK_BYTES] {
    let mut bytes = [0; BLOCK_BYTES];
    bytes[..2].copy_from_slice(&value.to_le_bytes());
    bytes
}

fn read(history: &mut History<Nor>, record_id: u64) -> (RecordMeta, Vec<u8>) {
    let mut bytes = vec![0; MAX_BATCH_BYTES];
    let record = history
        .read(
            Cursor {
                history_id: HISTORY,
                record_id,
            },
            &mut bytes,
        )
        .unwrap();
    bytes.truncate(record.len);
    (record.meta, bytes)
}

#[test]
fn held_boot_button_never_records_and_ptt_preserves_order_through_release() {
    let mut batch = [0; 2 * BLOCK_BYTES];
    let mut scratch = [0; UNIT];
    let mut voice = product(Nor::new(8), Peer::connected(1), &mut batch, &mut scratch);
    voice.input(Input::PowerAllowed(true), 0).unwrap();
    assert_eq!(voice.input(Input::Button(true), 0), Ok(Directive::None));
    assert_eq!(voice.input(Input::Button(true), 1), Ok(Directive::None));
    assert_eq!(voice.feedback(), Feedback::Idle);
    assert!(voice.peer_mut().starts.is_empty());

    arm(&mut voice);
    let id = begin(&mut voice, Input::Button(true), 1);
    assert_eq!(voice.input(Input::Button(true), 2), Ok(Directive::None));
    accepted(&mut voice, id, 0, 100, 20_000);
    assert_eq!(voice.feedback(), Feedback::Recording);
    assert_eq!(
        voice.progress(),
        Progress {
            accepted_samples: 320,
            committed_samples: 0
        }
    );
    accepted(&mut voice, id, 1, -200, 40_000);
    assert_eq!(
        voice.progress(),
        Progress {
            accepted_samples: 640,
            committed_samples: 640
        }
    );
    assert_eq!(
        voice.input(Input::Button(false), 40_100),
        Ok(Directive::Stop(id))
    );
    assert_eq!(
        voice.input(Input::Button(false), 40_200),
        Ok(Directive::None)
    );
    assert_eq!(voice.feedback(), Feedback::Finishing);
    accepted(&mut voice, id, 2, 300, 60_000); // final complete read after release
    voice.capture_joined(id, Ok(()), 60_100);

    assert_eq!(voice.feedback(), Feedback::AwaitingReply);
    let done = *voice.completion().unwrap();
    assert_eq!(done.end.committed_samples, 960);
    assert_eq!(done.accepted_samples, 960);
    assert_eq!(done.terminal.unwrap().record_id, 3);
    let command = voice.peer_mut().starts[0];
    assert!(!voice.reply(
        Command {
            peer: NonZeroU32::new(2).unwrap(),
            ..command
        },
        Reply::Note(7),
        60_200
    ));
    assert!(voice.reply(command, Reply::Note(7), 60_300));
    assert!(!voice.reply(command, Reply::Timer(8), 60_400));
    assert_eq!(
        voice.completion().unwrap().live,
        LiveOutcome::Replied(Reply::Note(7))
    );
    assert_eq!(voice.feedback(), Feedback::Committed);

    let (mut history, peer) = voice.into_parts();
    assert_eq!(peer.starts, [command]);
    assert_eq!(peer.finishes, [(command, 960)]);
    assert!(peer.aborts.is_empty());
    for (index, (frame, value)) in peer.frames.iter().zip([100, -200, 300]).enumerate() {
        assert_eq!(frame.command, command);
        assert_eq!(frame.meta.first_sample, index as u64 * 320);
        assert_eq!(frame.meta.timestamp_us, (index as u64 + 1) * 20_000);
        assert_eq!(frame.encoded, encoded(value));
    }
    assert_eq!(peer.frames.len(), 3);
    let (meta, bytes) = read(&mut history, 1);
    assert_eq!(meta.stream_id, done.clip_id);
    assert_eq!(meta.first_sample, 0);
    assert_eq!(meta.sample_count, 640);
    assert_eq!(meta.missing_before, Gap::None);
    assert_eq!(bytes, [encoded(100), encoded(-200)].concat());
    let (meta, bytes) = read(&mut history, 2);
    assert_eq!(meta.first_sample, 640);
    assert_eq!(meta.sample_count, 320);
    assert_eq!(bytes, encoded(300));
    let (meta, bytes) = read(&mut history, 3);
    assert_eq!(meta.stream_id, done.clip_id + 1);
    assert_eq!(meta.sample_count, 1);
    assert_eq!(meta.payload_format, END_FORMAT);
    assert_eq!(ClipEnd::decode(&bytes.try_into().unwrap()), Some(done.end));
}

#[test]
fn offline_command_stays_local_and_memo_or_extended_never_export_live() {
    let mut batch = [0; 2 * BLOCK_BYTES];
    let mut scratch = [0; UNIT];
    let mut voice = product(Nor::new(8), Peer::default(), &mut batch, &mut scratch);
    arm(&mut voice);
    let first = begin(&mut voice, Input::Button(true), 0);
    accepted(&mut voice, first, 0, 11, 20_000);
    voice.peer_mut().generation = NonZeroU32::new(2);
    accepted(&mut voice, first, 1, 12, 40_000);
    assert_eq!(
        voice.input(Input::Button(false), 40_100),
        Ok(Directive::Stop(first))
    );
    voice.capture_joined(first, Ok(()), 40_200);
    assert_eq!(
        voice.completion().unwrap().live,
        LiveOutcome::Pending(PendingReason::NoPeer)
    );
    assert_eq!(voice.feedback(), Feedback::Pending);

    for (index, input) in [Input::BeginMemo, Input::BeginExtended]
        .into_iter()
        .enumerate()
    {
        let time = 100_000 + index as u64 * 100_000;
        let id = begin(&mut voice, input, time);
        assert!(!voice.block(first, &pcm(2, 99, time), time).admitted);
        accepted(&mut voice, id, 0, 21 + index as i16, time + 20_000);
        assert_eq!(
            voice.input(Input::Stop, time + 20_100),
            Ok(Directive::Stop(id))
        );
        voice.capture_joined(id, Ok(()), time + 20_200);
        assert_eq!(voice.completion().unwrap().live, LiveOutcome::LocalOnly);
        assert_eq!(voice.feedback(), Feedback::Committed);
    }
    let (mut history, peer) = voice.into_parts();
    assert!(peer.starts.is_empty() && peer.frames.is_empty() && peer.finishes.is_empty());
    assert_eq!(read(&mut history, 1).1, [encoded(11), encoded(12)].concat());
    assert_eq!(read(&mut history, 3).1, encoded(21));
    assert_eq!(read(&mut history, 5).1, encoded(22));
}

#[test]
fn slow_or_replaced_peer_cannot_finish_incomplete_command_and_timeout_rejects_old_reply() {
    let mut batch = [0; 2 * BLOCK_BYTES];
    let mut scratch = [0; UNIT];
    let mut peer = Peer::connected(3);
    peer.fail_offer_at = Some(1);
    let mut voice = product(Nor::new(12), peer, &mut batch, &mut scratch);
    arm(&mut voice);
    let first = begin(&mut voice, Input::Button(true), 0);
    accepted(&mut voice, first, 0, 1, 20_000);
    accepted(&mut voice, first, 1, 2, 40_000);
    accepted(&mut voice, first, 2, 3, 60_000);
    voice.input(Input::Button(false), 60_100).unwrap();
    voice.capture_joined(first, Ok(()), 60_200);
    assert_eq!(
        voice.completion().unwrap().live,
        LiveOutcome::Pending(PendingReason::Peer(PeerError::Full))
    );
    assert_eq!(voice.peer_mut().frames.len(), 1);
    assert_eq!(voice.peer_mut().aborts.len(), 1);
    assert!(voice.peer_mut().finishes.is_empty());

    voice.peer_mut().fail_offer_at = None;
    let second = begin(&mut voice, Input::Button(true), 100_000);
    accepted(&mut voice, second, 0, 4, 120_000);
    let old = *voice.peer_mut().starts.last().unwrap();
    voice.peer_mut().generation = NonZeroU32::new(4);
    accepted(&mut voice, second, 1, 5, 140_000);
    voice.input(Input::Button(false), 140_100).unwrap();
    voice.capture_joined(second, Ok(()), 140_200);
    assert_eq!(
        voice.completion().unwrap().live,
        LiveOutcome::Pending(PendingReason::PeerChanged)
    );
    assert!(!voice.reply(old, Reply::Note(1), 140_300));
    assert!(voice.peer_mut().finishes.is_empty());

    let third = begin(&mut voice, Input::Button(true), 200_000);
    accepted(&mut voice, third, 0, 6, 220_000);
    voice.input(Input::Button(false), 220_100).unwrap();
    voice.capture_joined(third, Ok(()), 220_200);
    let current = *voice.peer_mut().starts.last().unwrap();
    let deadline = voice.next_deadline_us().unwrap();
    assert!(!voice.reply(old, Reply::Reminder(2), 220_300));
    voice.tick(deadline);
    assert_eq!(
        voice.completion().unwrap().live,
        LiveOutcome::Pending(PendingReason::ReplyTimeout)
    );
    assert!(!voice.reply(current, Reply::Timer(3), deadline));
    assert_eq!(voice.peer_mut().finishes, [(current, 320)]);
    assert_eq!(voice.peer_mut().aborts.last(), Some(&current));

    let third_time = deadline + 1;
    let fourth = begin(&mut voice, Input::Button(true), third_time);
    accepted(&mut voice, fourth, 0, 7, third_time + 20_000);
    voice
        .input(Input::Button(false), third_time + 20_100)
        .unwrap();
    voice.capture_joined(fourth, Ok(()), third_time + 20_200);
    let cancelled = *voice.peer_mut().starts.last().unwrap();
    voice.input(Input::Cancel, third_time + 20_300).unwrap();
    let complete = voice.completion().unwrap();
    assert!(complete.terminal.is_some());
    assert_eq!(
        complete.live,
        LiveOutcome::Pending(PendingReason::Interrupted)
    );
    assert_eq!(voice.peer_mut().aborts.last(), Some(&cancelled));
    assert!(!voice.reply(cancelled, Reply::Note(9), third_time + 20_400));
}

#[test]
fn capacity_reserves_terminal_record_and_refuses_new_capture_at_full_history() {
    let mut batch = [0; BLOCK_BYTES];
    let mut scratch = [0; UNIT];
    let mut voice = product(Nor::new(2), Peer::default(), &mut batch, &mut scratch);
    arm(&mut voice);
    let id = begin(&mut voice, Input::BeginExtended, 0);
    assert_eq!(
        voice.block(id, &pcm(0, 15, 20_000), 20_000),
        BlockResult {
            admitted: true,
            directive: Directive::Stop(id)
        }
    );
    assert!(!voice.block(id, &pcm(1, 16, 40_000), 40_000).admitted);
    voice.capture_joined(id, Err(OrderedError::Pending), 40_100);
    assert_eq!(voice.feedback(), Feedback::Finishing);
    voice.capture_joined(id, Ok(()), 40_200);
    let done = *voice.completion().unwrap();
    assert_eq!(
        done.end,
        ClipEnd {
            reason: EndReason::Capacity,
            committed_samples: 320,
            first_unavailable_sample: Some(320)
        }
    );
    assert_eq!(done.terminal.unwrap().record_id, 2);
    assert_eq!(voice.input(Input::BeginMemo, 50_000), Err(StartError::Full));
    let (mut history, _) = voice.into_parts();
    assert_eq!(read(&mut history, 1).1, encoded(15));
    assert_eq!(
        ClipEnd::decode(&read(&mut history, 2).1.try_into().unwrap()),
        Some(done.end)
    );
}

#[test]
fn power_and_input_loss_stop_recording_and_disarm_until_release() {
    let mut batch = [0; 2 * BLOCK_BYTES];
    let mut scratch = [0; UNIT];
    let mut voice = product(Nor::new(8), Peer::connected(1), &mut batch, &mut scratch);
    voice.input(Input::Button(false), 0).unwrap();
    assert_eq!(
        voice.input(Input::BeginExtended, 1),
        Err(StartError::LowBattery)
    );
    arm(&mut voice);
    let id = begin(&mut voice, Input::BeginExtended, 2);
    accepted(&mut voice, id, 0, 31, 20_000);
    assert_eq!(
        voice.input(Input::PowerAllowed(false), 20_100),
        Ok(Directive::Stop(id))
    );
    assert_eq!(voice.input(Input::InputLost, 20_200), Ok(Directive::None));
    assert!(!voice.block(id, &pcm(1, 32, 40_000), 40_000).admitted);
    voice.capture_joined(id, Ok(()), 40_100);
    let done = *voice.completion().unwrap();
    assert_eq!(done.end.reason, EndReason::InputLost);
    assert_eq!(done.end.committed_samples, 320);
    assert_eq!(done.end.first_unavailable_sample, Some(320));
    assert_eq!(done.fault, Some(Fault::InputLost));
    assert_eq!(voice.feedback(), Feedback::Error);
    voice.input(Input::PowerAllowed(true), 50_000).unwrap();
    assert_eq!(
        voice.input(Input::Button(true), 50_100),
        Ok(Directive::None)
    );
    assert_eq!(
        voice.input(Input::BeginMemo, 50_200),
        Err(StartError::Unarmed)
    );
    voice.input(Input::Button(false), 50_300).unwrap();
    assert!(matches!(
        voice.input(Input::Button(true), 50_400),
        Ok(Directive::Open(_))
    ));
}

#[test]
fn cancellation_discards_only_uncommitted_batch_and_capture_failure_seals_prefix() {
    let mut batch = [0; 2 * BLOCK_BYTES];
    let mut scratch = [0; UNIT];
    let mut voice = product(Nor::new(8), Peer::default(), &mut batch, &mut scratch);
    arm(&mut voice);
    let first = begin(&mut voice, Input::BeginMemo, 0);
    accepted(&mut voice, first, 0, 41, 20_000);
    accepted(&mut voice, first, 1, 42, 40_000);
    accepted(&mut voice, first, 2, 43, 60_000);
    assert_eq!(
        voice.input(Input::Cancel, 60_100),
        Ok(Directive::Stop(first))
    );
    assert!(!voice.block(first, &pcm(3, 44, 80_000), 80_000).admitted);
    voice.capture_joined(first, Ok(()), 80_100);
    let done = *voice.completion().unwrap();
    assert_eq!(done.accepted_samples, 960);
    assert_eq!(
        done.end,
        ClipEnd {
            reason: EndReason::Cancelled,
            committed_samples: 640,
            first_unavailable_sample: Some(640)
        }
    );
    let second = begin(&mut voice, Input::BeginMemo, 100_000);
    accepted(&mut voice, second, 0, 51, 120_000);
    let fault = OrderedError::Interrupted {
        fault: OrderedFault::Capture {
            next_sample: 320,
            error: DeviceError::Timeout,
        },
        retirement: None,
    };
    voice.capture_joined(second, Err(fault), 140_000);
    let done = *voice.completion().unwrap();
    assert_eq!(done.fault, Some(Fault::Capture(fault)));
    assert_eq!(
        done.end,
        ClipEnd {
            reason: EndReason::CaptureFailed,
            committed_samples: 320,
            first_unavailable_sample: Some(320)
        }
    );
    let (mut history, _) = voice.into_parts();
    assert_eq!(read(&mut history, 1).1, [encoded(41), encoded(42)].concat());
    assert_eq!(read(&mut history, 3).1, encoded(51));
}

#[test]
fn storage_commit_failure_is_not_reported_as_local_save_or_live_completion() {
    let mut batch = [0; BLOCK_BYTES];
    let mut scratch = [0; UNIT];
    let mut nor = Nor::new(4);
    nor.bytes[500] = 0; // A dirty body requires erase despite blank metadata.
    nor.fail_erase = true;
    let mut voice = product(nor, Peer::connected(1), &mut batch, &mut scratch);
    arm(&mut voice);
    let id = begin(&mut voice, Input::Button(true), 0);
    assert_eq!(
        voice.block(id, &pcm(0, 61, 20_000), 20_000),
        BlockResult {
            admitted: true,
            directive: Directive::Stop(id)
        }
    );
    voice.capture_joined(id, Ok(()), 20_100);
    let done = voice.completion().unwrap();
    assert_eq!(done.accepted_samples, 320);
    assert_eq!(done.end.committed_samples, 0);
    assert_eq!(done.terminal, None);
    assert_eq!(
        done.storage_failure,
        Some(StorageFailure {
            attempted: Some(Cursor {
                history_id: HISTORY,
                record_id: 1
            }),
            error: recording::Error::WriteFailed {
                phase: recording::WritePhase::Erase,
                cause: FlashError::Io
            }
        })
    );
    assert_eq!(voice.feedback(), Feedback::Error);
    let (history, peer) = voice.into_parts();
    assert_eq!(history.range(), Err(recording::Error::NeedsReopen));
    assert_eq!(peer.aborts.len(), 1);
    assert!(peer.finishes.is_empty());
}

#[test]
fn shared_inbox_covers_normal_flash_program_budget_and_control() {
    let mut batch = [0; BLOCK_BYTES];
    let mut scratch = [0; UNIT];
    let mut voice = product(Nor::new(4), Peer::connected(1), &mut batch, &mut scratch);
    arm(&mut voice);
    let id = begin(&mut voice, Input::Button(true), 0);
    let (events, _inbox) = voice_wearable::runtime::events();
    // Model 200 ms during which the storage owner cannot consume events.
    for index in 0..10 {
        events
            .audio(
                id,
                audio::Event::Block(&pcm(index, 17, (index + 1) * 20_000)),
            )
            .unwrap();
    }
    events.local(Input::Stop).unwrap();
    events.peer_ready();
    let next = pcm(10, 17, 220_000);
    let rejected = events.audio(id, audio::Event::Block(&next)).unwrap_err();
    assert_eq!(rejected.error, messaging::DeliveryError::Full);
}

// The owner loop uses the same acquisition, input and LED contracts for
// fixture and composed devices. Test-only sessions produce an in-flight tail
// on cancellation to verify join-before-commit and feedback ordering.
#[test]
fn runtime_joins_inflight_tail_before_finishing_and_reply() {
    use std::{cell::Cell, rc::Rc};
    use voice_wearable::runtime::{self, Events};

    struct Indicator(Rc<Cell<bool>>, bool);
    impl led::Led for Indicator {
        fn supported(&self) -> led::LedSet {
            led::LedSet::from_bits(1)
        }
        fn set(&mut self, index: u8, on: bool) -> Result<(), led::DeviceError> {
            assert_eq!(index, 0);
            if on && self.1 {
                return Err(led::DeviceError::Io);
            }
            self.0.set(on);
            Ok(())
        }
    }
    struct Buttons(Rc<Cell<bool>>);
    impl button::Session for Buttons {
        fn is_finished(&self) -> bool {
            self.0.get()
        }
        fn request_stop(&mut self) -> Result<(), button::Error> {
            Ok(())
        }
        fn join(&mut self) -> Result<(), button::Error> {
            self.0.set(true);
            Ok(())
        }
    }
    struct Gauge {
        first: Result<battery::Status, battery::Error>,
        later: Result<battery::Status, battery::Error>,
        reads: Cell<usize>,
    }
    impl battery::Device for Gauge {
        fn status(&self) -> Result<battery::Status, battery::Error> {
            let reads = self.reads.get();
            self.reads.set(reads + 1);
            if reads == 0 {
                self.first
            } else {
                self.later
            }
        }
    }
    let external = Ok(battery::Status {
        external_power: true,
        battery: battery::BatteryPresence::Unknown,
    });
    let unknown = Ok(battery::Status {
        external_power: false,
        battery: battery::BatteryPresence::Unknown,
    });
    let gauge = Gauge {
        first: external,
        later: unknown,
        reads: Cell::new(0),
    };
    struct Microphone {
        events: Events,
        id: SessionId,
        indicator: Rc<Cell<bool>>,
        joined: Rc<Cell<bool>>,
    }
    impl audio::OrderedStream for Microphone {
        fn request_stop(&mut self) {
            assert!(self.indicator.get());
            self.events
                .audio(
                    self.id,
                    audio::Event::Block(&pcm(1, 17, audio::monotonic_us())),
                )
                .unwrap();
        }
        fn is_finished(&self) -> bool {
            self.joined.get()
        }
        fn join(&mut self) -> Result<(), OrderedError> {
            self.joined.set(true);
            Ok(())
        }
    }
    let (events, inbox) = runtime::events();
    let mut batch = [0; MAX_BATCH_BYTES];
    let mut scratch = [0; ERASE];
    let voice = Voice::new(
        History::open(Nor::new(4), HISTORY, Retention::Preserve).unwrap(),
        Peer {
            runtime_events: Some(events.clone()),
            ..Peer::connected(7)
        },
        &mut batch,
        &mut scratch,
    )
    .unwrap();
    for pressed in [false, true] {
        events
            .button(button::Event::State(button::State {
                pressed,
                observed_us: audio::monotonic_us(),
            }))
            .unwrap();
    }
    let indicator = Rc::new(Cell::new(false));
    let joined = Rc::new(Cell::new(false));
    let button_joined = Rc::new(Cell::new(false));
    let (voice, result) = runtime::run(
        voice,
        events,
        inbox,
        Indicator(indicator.clone(), false),
        Buttons(button_joined.clone()),
        Some(&gauge),
        |id, events| {
            assert!(indicator.get());
            events
                .audio(id, audio::Event::Block(&pcm(0, 11, audio::monotonic_us())))
                .unwrap();
            events
                .button(button::Event::State(button::State {
                    pressed: false,
                    observed_us: audio::monotonic_us(),
                }))
                .unwrap();
            Ok(Microphone {
                events,
                id,
                indicator: indicator.clone(),
                joined: joined.clone(),
            })
        },
    );
    assert_eq!(result, Ok(()));
    assert_eq!(gauge.reads.get(), 1);
    assert!(joined.get() && button_joined.get());
    assert!(!indicator.get());
    let completed = voice.completion().unwrap();
    assert_eq!(completed.end.committed_samples, 640);
    assert_eq!(completed.live, LiveOutcome::Replied(Reply::Note(5)));
    assert_eq!(completed.end.reason, EndReason::Finished);
    let (_, peer) = voice.into_parts();
    assert_eq!(peer.frames.len(), 2);
    assert_eq!(peer.frames[0].encoded, encoded(11));
    assert_eq!(peer.frames[1].encoded, encoded(17));

    // Failure to show recording feedback forbids opening the microphone and
    // still joins the local input worker.
    let (events, inbox) = runtime::events();
    let voice = product(Nor::new(4), Peer::default(), &mut batch, &mut scratch);
    events.local(Input::PowerAllowed(true)).unwrap();
    events.local(Input::Button(false)).unwrap();
    events.local(Input::BeginMemo).unwrap();
    button_joined.set(false);
    let (voice, result) = runtime::run(
        voice,
        events,
        inbox,
        Indicator(indicator.clone(), true),
        Buttons(button_joined.clone()),
        None,
        |_, _| -> Result<Microphone, DeviceError> { panic!("microphone opened without feedback") },
    );
    assert_eq!(
        result,
        Err(runtime::RunError::Feedback(led::DeviceError::Io))
    );
    assert!(button_joined.get());
    assert_eq!(
        voice.completion().unwrap().fault,
        Some(Fault::FeedbackFailed)
    );
    assert!(!indicator.get());

    // An old Wake is already dequeued when the second peer turn triggers a
    // fresh readiness callback. The third turn must run before the deadline.
    let (events, inbox) = runtime::events();
    let peer = Peer {
        runtime_events: Some(events.clone()),
        wake_test: Some((0, audio::monotonic_us() + 1_000_000)),
        ..Peer::default()
    };
    let voice = product(Nor::new(4), peer, &mut batch, &mut scratch);
    events.peer_ready();
    button_joined.set(false);
    let (voice, result) = runtime::run(
        voice,
        events,
        inbox,
        Indicator(indicator.clone(), false),
        Buttons(button_joined.clone()),
        None,
        |_, _| -> Result<Microphone, DeviceError> { panic!("readiness opened microphone") },
    );
    assert_eq!(result, Ok(()));
    assert!(button_joined.get());
    let (_, peer) = voice.into_parts();
    assert_eq!(peer.wake_test.map(|(turn, _)| turn), Some(3));

    // A gauge failure or unknown/low charge denies capture, even when a
    // stale local power event was queued before the deliberate start.
    for status in [
        unknown,
        Ok(battery::Status {
            external_power: false,
            battery: battery::BatteryPresence::Absent,
        }),
        Ok(battery::Status {
            external_power: false,
            battery: battery::BatteryPresence::Present(battery::Battery {
                percent: None,
                charge_state: battery::ChargeState::Unknown,
            }),
        }),
        Err(battery::Error::Io),
        Ok(battery::Status {
            external_power: false,
            battery: battery::BatteryPresence::Present(battery::Battery {
                percent: Some(9),
                charge_state: battery::ChargeState::Discharging,
            }),
        }),
    ] {
        let gauge = Gauge {
            first: status,
            later: status,
            reads: Cell::new(0),
        };
        let (events, inbox) = runtime::events();
        let peer = Peer {
            runtime_events: Some(events.clone()),
            wake_test: Some((0, audio::monotonic_us() + 1_000_000)),
            ..Peer::default()
        };
        let mut voice = product(Nor::new(4), peer, &mut batch, &mut scratch);
        arm(&mut voice);
        events.local(Input::PowerAllowed(true)).unwrap();
        events.local(Input::BeginMemo).unwrap();
        button_joined.set(false);
        let (voice, result) = runtime::run(
            voice,
            events,
            inbox,
            Indicator(indicator.clone(), false),
            Buttons(button_joined.clone()),
            Some(&gauge),
            |_, _| -> Result<Microphone, DeviceError> { panic!("unsafe power admitted capture") },
        );
        assert_eq!(result, Ok(()));
        assert_eq!(voice.start_error(), Some(StartError::LowBattery));
        assert_eq!(gauge.reads.get(), 1);
        assert!(voice.completion().is_none());
    }

    // A previously granted sync must wake at its power deadline and revoke
    // on gauge failure even when there are no input or transport events.
    let gauge = Gauge {
        first: Ok(battery::Status {
            external_power: false,
            battery: battery::BatteryPresence::Present(battery::Battery {
                percent: Some(10),
                charge_state: battery::ChargeState::Discharging,
            }),
        }),
        later: Err(battery::Error::Io),
        reads: Cell::new(0),
    };
    let (events, inbox) = runtime::events();
    let peer = Peer {
        runtime_events: Some(events.clone()),
        stop_on_revocation: true,
        ..Peer::connected(7)
    };
    let mut voice = product(Nor::new(4), peer, &mut batch, &mut scratch);
    arm(&mut voice);
    voice.input(Input::BeginSync, 0).unwrap();
    button_joined.set(false);
    let start = audio::monotonic_us();
    let (voice, result) = runtime::run(
        voice,
        events,
        inbox,
        Indicator(indicator.clone(), false),
        Buttons(button_joined.clone()),
        Some(&gauge),
        |_, _| -> Result<Microphone, DeviceError> { panic!("sync opened microphone") },
    );
    assert_eq!(result, Ok(()));
    assert_eq!(gauge.reads.get(), 2);
    assert!(audio::monotonic_us() - start >= 1_000_000);
    assert_eq!(
        voice.into_parts().1.revocations,
        [NonZeroU32::new(7).unwrap()]
    );

    // A local EndSync or terminal shutdown is already admitted when the
    // owner prepares the next peer turn. No further partial history bytes
    // may advance, and capture remains closed.
    for revocation in [
        Revocation::LocalQueued,
        Revocation::ShutdownAfterFragment,
        Revocation::ShutdownInDemand,
    ] {
        let (events, inbox) = runtime::events();
        let generation = NonZeroU32::new(7).unwrap();
        let peer = Peer {
            runtime_events: Some(events.clone()),
            history_order: Some(HistoryOrder {
                demand: HistoryDemand {
                    peer: generation,
                    id: 1,
                    cursor: Cursor {
                        history_id: HISTORY,
                        record_id: 1,
                    },
                    offset: 0,
                },
                revocation,
                turn: 0,
                pending: false,
                fragments: 0,
            }),
            ..Peer::connected(7)
        };
        let nor = Nor::new(4);
        let reads = nor.reads.clone();
        let mut voice = product(nor, peer, &mut batch, &mut scratch);
        arm(&mut voice);
        let id = begin(&mut voice, Input::BeginMemo, 0);
        accepted(&mut voice, id, 0, 11, 20_000);
        accepted(&mut voice, id, 1, 17, 40_000);
        voice.input(Input::Stop, 40_100).unwrap();
        voice.capture_joined(id, Ok(()), 40_200);
        voice.input(Input::BeginSync, 40_300).unwrap();
        let reads_before = reads.get();
        button_joined.set(false);
        let (voice, result) = runtime::run(
            voice,
            events,
            inbox,
            Indicator(indicator.clone(), false),
            Buttons(button_joined.clone()),
            None,
            |_, _| -> Result<Microphone, DeviceError> { panic!("history opened microphone") },
        );
        assert_eq!(result, Ok(()));
        assert!(button_joined.get());
        let (_, peer) = voice.into_parts();
        assert_eq!(peer.revocations, [generation]);
        let order = peer.history_order.unwrap();
        assert_eq!(
            order.turn,
            match revocation {
                Revocation::LocalQueued => 3,
                Revocation::ShutdownAfterFragment => 2,
                Revocation::ShutdownInDemand => 1,
            }
        );
        assert_eq!(
            order.fragments,
            usize::from(revocation != Revocation::ShutdownInDemand)
        );
        if revocation == Revocation::ShutdownInDemand {
            assert_eq!(
                reads.get(),
                reads_before,
                "flash read after terminal demand"
            );
        }
        assert!(!order.pending);
    }
}

#[test]
fn unavailable_assistant_preserves_button_clip() {
    let history = History::open(Nor::new(4), HISTORY, Retention::Preserve).unwrap();
    let mut batch = [0; MAX_BATCH_BYTES];
    let mut scratch = [0; UNIT];
    let mut voice = Voice::new(history, None::<Peer>, &mut batch, &mut scratch).unwrap();
    voice.input(Input::PowerAllowed(true), 0).unwrap();
    voice.input(Input::Button(false), 0).unwrap();
    let Directive::Open(id) = voice.input(Input::Button(true), 1).unwrap() else {
        panic!("offline button failed to start a local clip");
    };
    assert!(voice.block(id, &pcm(0, 17, 20_000), 20_000).admitted);
    voice.input(Input::Button(false), 20_100).unwrap();
    voice.capture_joined(id, Ok(()), 20_200);
    let complete = voice.completion().unwrap();
    assert_eq!(complete.end.committed_samples, 320);
    assert!(complete.terminal.is_some());
    assert_eq!(complete.live, LiveOutcome::Pending(PendingReason::NoPeer));
}

#[test]
fn history_requires_local_current_peer_admission_and_reuses_idle_storage() {
    let nor = Nor::new(6);
    let reads = nor.reads.clone();
    let mut batch = [0; 2 * BLOCK_BYTES];
    let mut scratch = [0; UNIT];
    let mut voice = product(nor, Peer::connected(7), &mut batch, &mut scratch);
    assert_eq!(voice.input(Input::BeginSync, 0), Err(StartError::Unarmed));
    arm(&mut voice);
    let id = begin(&mut voice, Input::BeginMemo, 0);
    accepted(&mut voice, id, 0, 11, 20_000);
    accepted(&mut voice, id, 1, 17, 40_000);
    voice.input(Input::Stop, 40_100).unwrap();
    voice.capture_joined(id, Ok(()), 40_200);
    let mut demand = HistoryDemand {
        peer: NonZeroU32::new(7).unwrap(),
        id: 1,
        cursor: Cursor {
            history_id: HISTORY,
            record_id: 1,
        },
        offset: 0,
    };
    let before = reads.get();
    voice.serve_history(demand, 40_300).unwrap();
    assert_eq!(
        voice.peer_mut().history.last().unwrap().result,
        Err(HistoryStatus::Unavailable)
    );
    assert_eq!(reads.get(), before);
    voice.input(Input::BeginSync, 40_400).unwrap();
    voice.serve_history(demand, 40_500).unwrap();
    let expected = [encoded(11), encoded(17)].concat();
    let (record, payload) = voice
        .peer_mut()
        .history
        .last()
        .unwrap()
        .result
        .as_ref()
        .unwrap();
    assert_eq!(record.meta.sample_count, 640);
    assert_eq!(payload, &expected);
    let after = reads.get();
    assert!(after > before);
    demand.offset = 196;
    voice.serve_history(demand, 40_600).unwrap();
    assert_eq!(
        reads.get(),
        after,
        "subsequent chunks reuse the validated batch"
    );
    demand.offset = expected.len() as u32;
    voice.serve_history(demand, 40_700).unwrap();
    assert_eq!(
        voice.peer_mut().history.last().unwrap().result,
        Err(HistoryStatus::InvalidOffset)
    );
    voice.peer_mut().generation = NonZeroU32::new(8);
    assert_eq!(voice.serve_history(demand, 40_800), Err(PeerError::Closed));
    assert_eq!(voice.peer_mut().revocations, [demand.peer]);
    demand.peer = NonZeroU32::new(8).unwrap();
    demand.offset = 0;
    voice.serve_history(demand, 40_900).unwrap();
    assert_eq!(
        voice.peer_mut().history.last().unwrap().result,
        Err(HistoryStatus::Unavailable)
    );
    assert_eq!(reads.get(), after);
    voice.input(Input::BeginSync, 41_000).unwrap();
    voice.input(Input::EndSync, 41_100).unwrap();
    voice.serve_history(demand, 41_200).unwrap();
    assert_eq!(
        voice.peer_mut().history.last().unwrap().result,
        Err(HistoryStatus::Unavailable)
    );
    voice.input(Input::BeginSync, 41_300).unwrap();
    let next = begin(&mut voice, Input::BeginExtended, 41_400);
    assert_eq!(voice.peer_mut().revocations.last(), Some(&demand.peer));
    let started = reads.get();
    voice.serve_history(demand, 41_500).unwrap();
    assert_eq!(
        voice.peer_mut().history.last().unwrap().result,
        Err(HistoryStatus::Unavailable)
    );
    assert_eq!(reads.get(), started);
    voice.input(Input::Cancel, 41_600).unwrap();
    voice.capture_joined(next, Ok(()), 41_700);
}

/// Qualification using the real pinned SDK, Pairing and Transfer over a
/// fragmented loopback byte stream. The independent Python peer uses TLS-PSK.
#[test]
#[ignore = "requires the native TLS qualification profile and Python 3.13+ PSK support"]
fn authenticated_peer_orders_finish_after_live_and_rejects_stale_replies() {
    use connectivity::ble::{Link, Listener, Pairing, PeripheralError};
    use std::{
        cell::Cell,
        io::{self, BufRead, BufReader, Read, Write},
        net::{Shutdown, TcpListener, TcpStream},
        process::{Child, Command as Process, Stdio},
        rc::Rc,
        time::{Duration, Instant},
    };
    use voice_wearable::{ble::BleAssistant, runtime::RuntimePeer};

    struct Fragmented {
        stream: TcpStream,
        credit: Rc<Cell<usize>>,
    }
    impl Read for Fragmented {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            let count = bytes.len().min(20);
            self.stream.read(&mut bytes[..count])
        }
    }
    impl Write for Fragmented {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let credit = self.credit.get();
            if credit == 0 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let count = self
                .stream
                .write(&bytes[..bytes.len().min(20).min(credit)])?;
            if credit != usize::MAX {
                self.credit.set(credit - count);
            }
            Ok(count)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Link for Fragmented {
        fn abort(&mut self) {
            let _ = self.stream.shutdown(Shutdown::Both);
        }
    }
    struct Loopback {
        listener: TcpListener,
        credit: Rc<Cell<usize>>,
    }
    impl Listener for Loopback {
        type Transport = Fragmented;
        fn accept(&mut self) -> Result<Option<Fragmented>, PeripheralError> {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    stream
                        .set_nonblocking(true)
                        .map_err(|_| PeripheralError::Io)?;
                    stream.set_nodelay(true).map_err(|_| PeripheralError::Io)?;
                    Ok(Some(Fragmented {
                        stream,
                        credit: self.credit.clone(),
                    }))
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
                Err(_) => Err(PeripheralError::Io),
            }
        }
    }
    struct Client(Child);
    impl Drop for Client {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn pump<P: flash::Partition, T: RuntimePeer>(
        voice: &mut Voice<'_, P, T>,
        until: Instant,
    ) -> voice_wearable::runtime::PeerTurn {
        assert!(Instant::now() < until, "independent peer timed out");
        let now = audio::monotonic_us();
        let turn = voice.peer_mut().service(now);
        assert!(turn.live_lost.is_none(), "unexpected live expiry");
        voice.tick(audio::monotonic_us());
        if let Some(demand) = turn.history {
            voice.serve_history(demand, audio::monotonic_us()).unwrap();
        }
        if voice
            .peer_mut()
            .next_deadline_us()
            .is_none_or(|deadline| deadline > audio::monotonic_us())
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        turn
    }
    fn demand<P: flash::Partition, T: RuntimePeer>(
        voice: &mut Voice<'_, P, T>,
        until: Instant,
    ) -> HistoryDemand {
        loop {
            let turn = pump(voice, until);
            assert!(turn.reply.is_none());
            if let Some(demand) = turn.history {
                return demand;
            }
        }
    }

    let mut identity = tls::open().expect("select the native TLS test profile");
    identity.reserve_connection_buffers(1).unwrap();
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let credit = Rc::new(Cell::new(usize::MAX));
    let pairing = Pairing::with_key(
        Loopback {
            listener,
            credit: credit.clone(),
        },
        &identity,
        &[7; 32],
        Instant::now() + Duration::from_secs(15),
        false,
    )
    .unwrap();
    let python =
        std::env::var_os("NXRS_TEST_PYTHON").expect("set NXRS_TEST_PYTHON to Python 3.13+");
    let mut client = Client(
        Process::new(python)
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/ble_peer.py"))
            .arg(port.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut batch = [0; MAX_BATCH_BYTES];
    let mut scratch = [0; ERASE];
    let mut voice = Voice::new(
        History::open(Nor::new(8), HISTORY, Retention::Preserve).unwrap(),
        BleAssistant::new(pairing),
        &mut batch,
        &mut scratch,
    )
    .unwrap();
    let until = Instant::now() + Duration::from_secs(8);
    while voice.peer_mut().authenticated_generation().is_none() {
        assert!(pump(&mut voice, until).reply.is_none());
    }
    let generation = voice.peer_mut().authenticated_generation().unwrap();
    // Allow exactly one fragment of the history status, then apply transport
    // backpressure. The control/live slots may be admitted during this frame.
    credit.set(20);
    while credit.get() != 0 {
        assert!(pump(&mut voice, until).reply.is_none());
    }
    voice
        .input(Input::PowerAllowed(true), audio::monotonic_us())
        .unwrap();
    voice
        .input(Input::Button(false), audio::monotonic_us())
        .unwrap();
    let Directive::Open(id) = voice
        .input(Input::Button(true), audio::monotonic_us())
        .unwrap()
    else {
        panic!("no local capture");
    };
    let now = audio::monotonic_us();
    assert!(voice.block(id, &pcm(0, 123, now), now).admitted);
    assert_eq!(
        voice
            .input(Input::Button(false), audio::monotonic_us())
            .unwrap(),
        Directive::Stop(id)
    );
    voice.capture_joined(id, Ok(()), audio::monotonic_us());
    let committed = voice.completion().unwrap();
    assert!(committed.terminal.is_some());
    let clip_id = committed.clip_id;
    assert_eq!(voice.feedback(), Feedback::AwaitingReply);
    // TLS 1.2 AES-GCM adds 29 bytes per record (header, explicit IV, tag).
    // Release the remainder of Status (31 plaintext + 29 - 20) and Begin
    // (32 plaintext + 29); hold Live until the peer sends an early fragment.
    credit.set(101);
    while credit.get() != 0 {
        assert!(pump(&mut voice, until).reply.is_none());
    }
    let mut signal = String::new();
    BufReader::new(client.0.stdout.take().unwrap())
        .read_line(&mut signal)
        .unwrap();
    assert_eq!(signal, "premature\n");
    credit.set(usize::MAX);
    loop {
        if let Some((command, reply)) = pump(&mut voice, until).reply {
            assert_eq!(
                command,
                voice_wearable::Command {
                    peer: generation,
                    session: id,
                    clip_id
                }
            );
            assert_eq!(reply, Reply::Reminder(77));
            assert!(voice.reply(command, reply, audio::monotonic_us()));
            break;
        }
    }
    assert_eq!(
        voice.completion().unwrap().live,
        LiveOutcome::Replied(Reply::Reminder(77))
    );
    // A local memo supplies a multi-chunk committed record without live export.
    let now = audio::monotonic_us();
    let Directive::Open(memo) = voice.input(Input::BeginMemo, now).unwrap() else {
        panic!("no memo");
    };
    assert!(voice.block(memo, &pcm(0, 11, now), now).admitted);
    let now = audio::monotonic_us();
    assert!(voice.block(memo, &pcm(1, 17, now), now).admitted);
    voice.input(Input::Stop, now).unwrap();
    voice.capture_joined(memo, Ok(()), audio::monotonic_us());
    assert_eq!(voice.completion().unwrap().terminal.unwrap().record_id, 4);
    // Cancel a new PTT before the pending Begin and Live have a transport
    // turn. The adapter must retire the authenticated generation atomically.
    let now = audio::monotonic_us();
    let Directive::Open(next) = voice.input(Input::Button(true), now).unwrap() else {
        panic!("no second capture");
    };
    assert!(voice.block(next, &pcm(0, 456, now), now).admitted);
    assert_eq!(
        voice.input(Input::Cancel, audio::monotonic_us()).unwrap(),
        Directive::Stop(next)
    );
    voice.capture_joined(next, Ok(()), audio::monotonic_us());
    assert_eq!(voice.peer_mut().authenticated_generation(), None);
    assert_eq!(voice.completion().unwrap().end.reason, EndReason::Cancelled);
    voice
        .input(Input::Button(false), audio::monotonic_us())
        .unwrap();
    let input = client.0.stdin.as_mut().unwrap();
    input.write_all(b"done\n").unwrap();

    // A second peer has no grant. After explicit local permission it saves
    // the first 196 bytes of the memo and disconnects before its ACK.
    let denied = demand(&mut voice, until);
    assert_ne!(denied.peer, generation);
    assert_eq!(
        (denied.id, denied.cursor.record_id, denied.offset),
        (1, 3, 0)
    );
    voice
        .input(Input::BeginSync, audio::monotonic_us())
        .unwrap();
    input.write_all(b"grant\n").unwrap();
    let prefix = demand(&mut voice, until);
    assert_eq!((prefix.peer, prefix.id, prefix.offset), (denied.peer, 2, 0));

    // The third generation cannot reuse that grant. A new local action
    // authorizes its resume at the saved offset. Its next request comes
    // after the final ACK, then recording revokes the outstanding archive.
    let denied = demand(&mut voice, until);
    assert_ne!(denied.peer, prefix.peer);
    assert_eq!((denied.id, denied.offset), (1, 196));
    voice
        .input(Input::BeginSync, audio::monotonic_us())
        .unwrap();
    input.write_all(b"grant2\n").unwrap();
    let resumed = demand(&mut voice, until);
    assert_eq!(
        (resumed.peer, resumed.id, resumed.offset),
        (denied.peer, 2, 196)
    );
    let pending = demand(&mut voice, until);
    assert_eq!(
        (pending.peer, pending.id, pending.offset),
        (denied.peer, 3, 0)
    );
    let Directive::Open(next) = voice
        .input(Input::BeginMemo, audio::monotonic_us())
        .unwrap()
    else {
        panic!("no capture after sync");
    };
    assert_eq!(voice.peer_mut().authenticated_generation(), None);
    voice.input(Input::Cancel, audio::monotonic_us()).unwrap();
    voice.capture_joined(next, Ok(()), audio::monotonic_us());
    assert!(client.0.wait().unwrap().success());
    drop(voice);

    // Expiry destroys the listener and key. Only a deliberate re-arm may
    // reopen it; a failed attempt causes no periodic respawn.
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let expired_port = listener.local_addr().unwrap().port();
    let expired = Pairing::with_key(
        Loopback {
            listener,
            credit: credit.clone(),
        },
        &identity,
        &[7; 32],
        Instant::now(),
        false,
    )
    .unwrap();
    let attempts = Cell::new(0);
    let new_port = Cell::new(0);
    let mut reopened = BleAssistant::renewable(expired, || {
        attempts.set(attempts.get() + 1);
        if attempts.get() == 1 {
            return Err(PeerError::Closed);
        }
        // The previous listener must be released before this bind succeeds.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, expired_port)).unwrap();
        listener.set_nonblocking(true).unwrap();
        new_port.set(listener.local_addr().unwrap().port());
        Pairing::with_key(
            Loopback {
                listener,
                credit: credit.clone(),
            },
            &identity,
            &[7; 32],
            Instant::now() + Duration::from_secs(15),
            false,
        )
        .map_err(|_| PeerError::Io)
    });
    assert!(reopened.service(audio::monotonic_us()).history.is_none());
    assert_eq!(reopened.next_deadline_us(), None);
    assert_eq!(attempts.get(), 0);
    assert_eq!(
        reopened.rearm(audio::monotonic_us()),
        Err(PeerError::Closed)
    );
    reopened.service(audio::monotonic_us());
    assert_eq!(attempts.get(), 1);
    assert_eq!(reopened.next_deadline_us(), None);
    reopened.rearm(audio::monotonic_us()).unwrap();
    reopened.rearm(audio::monotonic_us()).unwrap(); // healthy lease is unchanged
    assert_eq!(attempts.get(), 2);
    let mut fresh_client = Client(
        Process::new(std::env::var_os("NXRS_TEST_PYTHON").unwrap())
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/ble_peer.py"))
            .arg(new_port.get().to_string())
            .arg("live-rate")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let until = Instant::now() + Duration::from_secs(8);
    while reopened.authenticated_generation().is_none() {
        assert!(Instant::now() < until, "renewed lease did not authenticate");
        reopened.service(audio::monotonic_us());
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_ne!(reopened.authenticated_generation(), Some(generation));
    assert_eq!(attempts.get(), 2);
    // Replay two seconds of accelerated source delivery through the renewed
    // authenticated session. Every block carries its actual admission time;
    // the independent peer validates sequence, IMA bytes and terminal count.
    let mut voice = Voice::new(
        History::open(Nor::new(64), HISTORY, Retention::Preserve).unwrap(),
        reopened,
        &mut batch,
        &mut scratch,
    )
    .unwrap();
    let now = audio::monotonic_us();
    voice.input(Input::PowerAllowed(true), now).unwrap();
    voice.input(Input::Button(false), now).unwrap();
    let Directive::Open(id) = voice.input(Input::Button(true), now).unwrap() else {
        panic!("no rate-test capture");
    };
    let started = Instant::now();
    for index in 0..200 {
        let now = audio::monotonic_us();
        assert!(voice.block(id, &pcm(index, 123, now), now).admitted);
        let next = started + Duration::from_millis(10 * (index + 1));
        loop {
            assert!(pump(&mut voice, until).reply.is_none());
            if Instant::now() >= next {
                break;
            }
        }
    }
    voice
        .input(Input::Button(false), audio::monotonic_us())
        .unwrap();
    voice.capture_joined(id, Ok(()), audio::monotonic_us());
    loop {
        if let Some((command, reply)) = pump(&mut voice, until).reply {
            assert_eq!(reply, Reply::Reminder(200));
            assert!(voice.reply(command, reply, audio::monotonic_us()));
            break;
        }
    }
    let completed = voice.completion().unwrap();
    assert_eq!(completed.accepted_samples, 64_000);
    assert_eq!(completed.end.committed_samples, 64_000);
    assert!(completed.terminal.is_some());
    assert_eq!(completed.live, LiveOutcome::Replied(Reply::Reminder(200)));
    let seconds = started.elapsed().as_secs_f64();
    assert!(seconds < 4.0, "native peer fell below 50 blocks/s: {seconds:.3}s");
    println!(
        "LIVE_RATE blocks=200 samples=64000 seconds={seconds:.3} encoded_bytes_per_second={:.1}",
        32_800.0 / seconds
    );
    fresh_client
        .0
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"done\n")
        .unwrap();
    assert!(fresh_client.0.wait().unwrap().success());
}
