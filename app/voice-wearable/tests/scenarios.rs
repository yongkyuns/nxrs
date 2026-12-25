//! Deterministic product scenarios using real IMA and recording history.
use audio::{codec::ima_adpcm::BLOCK_BYTES, DeviceError, OrderedBlock, OrderedError, OrderedFault};
use flash::{Error as FlashError, Geometry, Partition};
use recording::{Cursor, Gap, History, RecordMeta, Retention};
use std::num::NonZeroU32;
use voice_wearable::*;

const ERASE: usize = 1024;
const UNIT: usize = 32;
const HISTORY: u64 = 99;

struct Nor {
    bytes: Vec<u8>,
    fail_erase: bool,
}

impl Nor {
    fn new(slots: usize) -> Self {
        Self {
            bytes: vec![0xff; slots * ERASE],
            fail_erase: false,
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

#[derive(Default)]
struct Peer {
    generation: Option<NonZeroU32>,
    fail_offer_at: Option<usize>,
    starts: Vec<Command>,
    frames: Vec<WireBlock>,
    finishes: Vec<(Command, u64)>,
    aborts: Vec<Command>,
    runtime_events: Option<voice_wearable::runtime::Events>,
    replied: bool,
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
}

impl voice_wearable::runtime::RuntimePeer for Peer {
    fn service(&mut self, _: u64) -> voice_wearable::runtime::PeerTurn {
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
            };
        }
        voice_wearable::runtime::PeerTurn::default()
    }
    fn next_deadline_us(&self) -> Option<u64> {
        self.finishes
            .last()
            .filter(|_| !self.replied)
            .map(|_| audio::monotonic_us())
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
    events.local(Input::PowerAllowed(true)).unwrap();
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
}
