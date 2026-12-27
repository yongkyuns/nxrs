//! Owner-local scheduled health summaries and optional blocking NOR task.
//! Acquisition publishes latest observations; it never accesses flash or the
//! history request/reply channels.
use crate::Snapshot;
use connectivity::ble::transfer::HistoryDemand;
use flash::Partition;
use recording::{Cursor, Gap, History, Range, Record, RecordMeta, Retention};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HistoryState {
    #[default]
    Unavailable,
    Starting,
    Ready,
    Full,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HistoryView {
    pub state: HistoryState,
    /// Set only when a committed range can be offered to this current peer.
    pub peer: Option<connectivity::ble::transfer::Peer>,
    pub granted: bool,
}

/// Latest four retained record positions, oldest to newest. Missing or
/// corrupt records, and independently unavailable fields, remain absent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Recent {
    pub points: [Option<HistoryPoint>; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryPoint {
    pub steps: Option<u32>,
    pub pulse: Option<u16>,
}

impl Recent {
    pub fn push(&mut self, point: Option<HistoryPoint>) {
        self.points.rotate_left(1);
        self.points[3] = point;
    }
}

const SUMMARY_INTERVAL: Duration = Duration::from_secs(60);
pub const PAYLOAD_FORMAT: u16 = 3;
pub const PAYLOAD_VERSION: u16 = 1;
const PAYLOAD_BYTES: usize = 17;
// Initial reservation for the synchronous History/descriptor owner. The
// payload and scratch allocations are kept outside its steady-state stack.
const STACK_BYTES: usize = 4096;

/// One health history observation in the watch-owned record format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summary {
    utc_minute: Option<u64>,
    steps: Option<u32>,
    pulse: Option<u16>,
    temperature: Option<i16>,
}

impl Summary {
    pub fn from_snapshot(snapshot: Snapshot) -> Option<Self> {
        if snapshot.steps.is_none()
            && snapshot.heart_rate_bpm.is_none()
            && snapshot.temperature_centi_c.is_none()
        {
            return None;
        }
        Some(Self {
            utc_minute: snapshot.utc_minute,
            steps: snapshot.steps,
            pulse: snapshot.heart_rate_bpm,
            temperature: snapshot.temperature_centi_c,
        })
    }

    pub fn point(self) -> HistoryPoint {
        HistoryPoint {
            steps: self.steps,
            pulse: self.pulse,
        }
    }

    // Independent field validity; UTC is optional and never the source clock.
    // Flags, UTC minute u64 LE, step count u32 LE, pulse bpm u16 LE, temperature centi-C i16 LE.
    pub fn encode(self) -> [u8; PAYLOAD_BYTES] {
        let mut bytes = [0; PAYLOAD_BYTES];
        bytes[0] = u8::from(self.utc_minute.is_some())
            | (u8::from(self.steps.is_some()) << 1)
            | (u8::from(self.pulse.is_some()) << 2)
            | (u8::from(self.temperature.is_some()) << 3);
        bytes[1..9].copy_from_slice(&self.utc_minute.unwrap_or_default().to_le_bytes());
        bytes[9..13].copy_from_slice(&self.steps.unwrap_or_default().to_le_bytes());
        bytes[13..15].copy_from_slice(&self.pulse.unwrap_or_default().to_le_bytes());
        bytes[15..17].copy_from_slice(&self.temperature.unwrap_or_default().to_le_bytes());
        bytes
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Scheduled {
    sequence: u64,
    timestamp_us: u64,
    gap: Gap,
    summary: Summary,
}

/// One scheduled observation per minute. If the display owner is delayed,
/// advance past missed slots instead of manufacturing historical readings.
/// The next admitted sample describes gaps relative to the last known commit.
pub(crate) struct Schedule {
    next: Instant,
    sequence: u64,
    committed: Option<u64>,
}

impl Schedule {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            next: now + SUMMARY_INTERVAL,
            sequence: 0,
            committed: None,
        }
    }

    pub(crate) fn deadline(&self) -> Instant {
        self.next
    }

    pub(crate) fn due(
        &mut self,
        now: Instant,
        timestamp_us: u64,
        snapshot: Snapshot,
    ) -> Option<Scheduled> {
        if now < self.next {
            return None;
        }
        let elapsed = now.duration_since(self.next);
        let skipped = elapsed.as_secs() / SUMMARY_INTERVAL.as_secs();
        // Preserve the original cadence in monotonic time, independent of UTC corrections.
        let remainder = elapsed - Duration::from_secs(skipped * SUMMARY_INTERVAL.as_secs());
        self.next = now + (SUMMARY_INTERVAL - remainder);
        let sequence = self.sequence.checked_add(skipped)?;
        self.sequence = sequence.checked_add(1)?;
        let summary = Summary::from_snapshot(snapshot)?;
        let previous = self.committed.map_or(0, |sequence| sequence + 1);
        let missing = sequence.checked_sub(previous)?;
        let gap = match u32::try_from(missing) {
            Ok(0) => Gap::None,
            Ok(count) if count < u32::MAX => Gap::Known(count),
            _ => Gap::Unknown,
        };
        Some(Scheduled {
            sequence,
            timestamp_us,
            gap,
            summary,
        })
    }

    pub(crate) fn committed(&mut self, sequence: u64) {
        self.committed = Some(sequence);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StorageError {
    History(recording::Error),
    Workspace,
    Worker,
}
impl From<recording::Error> for StorageError {
    fn from(error: recording::Error) -> Self {
        Self::History(error)
    }
}

#[derive(Clone, Copy)]
enum Command {
    Commit(Scheduled),
    Read(HistoryDemand),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadSummary {
    pub record: Record,
    pub bytes: [u8; PAYLOAD_BYTES],
}

impl ReadSummary {
    pub fn point(self) -> HistoryPoint {
        HistoryPoint {
            steps: (self.bytes[0] & 2 != 0)
                .then(|| u32::from_le_bytes(self.bytes[9..13].try_into().unwrap())),
            pulse: (self.bytes[0] & 4 != 0)
                .then(|| u16::from_le_bytes(self.bytes[13..15].try_into().unwrap())),
        }
    }
}

pub fn read_summary<P: Partition>(
    history: &mut History<P>,
    cursor: Cursor,
) -> Result<ReadSummary, recording::Error> {
    let mut bytes = [0; PAYLOAD_BYTES];
    let record = history.read(cursor, &mut bytes)?;
    if record.len != bytes.len()
        || record.meta.payload_format != PAYLOAD_FORMAT
        || record.meta.payload_version != PAYLOAD_VERSION
        || record.meta.sample_count != 1
        || bytes[0] & !0x0f != 0
    {
        return Err(recording::Error::Corrupt);
    }
    Ok(ReadSummary { record, bytes })
}

fn read_recent<P: Partition>(
    history: &mut History<P>,
    range: Range,
) -> Result<Recent, StorageError> {
    let mut recent = Recent::default();
    let start = range.first.record_id.max(
        range
            .next
            .record_id
            .saturating_sub(recent.points.len() as u64),
    );
    for record_id in start..range.next.record_id {
        let cursor = Cursor {
            history_id: range.first.history_id,
            record_id,
        };
        match read_summary(history, cursor) {
            Ok(summary) => recent.push(Some(summary.point())),
            Err(
                recording::Error::Incomplete
                | recording::Error::Corrupt
                | recording::Error::BufferTooSmall { .. }
                | recording::Error::AmbiguousIdentity,
            ) => recent.push(None),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(recent)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reply {
    Ready {
        range: Range,
        full: bool,
        recent: Recent,
    },
    Commit {
        sequence: u64,
        point: HistoryPoint,
        result: Result<(Cursor, Range, bool), recording::Error>,
    },
    Read {
        demand: HistoryDemand,
        result: Result<ReadSummary, recording::Error>,
    },
    Retired(StorageError),
}

#[derive(Default)]
struct ThreadState {
    stopping: AtomicBool,
    closed: AtomicBool,
}

struct NotifyOnDrop<'a, F: Fn()> {
    wake: F,
    closed: &'a AtomicBool,
}
impl<F: Fn()> Drop for NotifyOnDrop<'_, F> {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        (self.wake)();
    }
}

/// One storage task prevents sector erase and program latency from blocking
/// display/input and authenticated peer turns. At most one summary and one
/// history read are in flight, so a reply always has a reserved queue slot.
pub(crate) struct Storage {
    sender: Option<messaging::Sender<Command>>,
    replies: messaging::Inbox<Reply>,
    state: Arc<ThreadState>,
    worker: Option<JoinHandle<Result<(), StorageError>>>,
    result: Result<(), StorageError>,
    ready: bool,
    record_pending: bool,
    read_pending: bool,
    retired: bool,
}

impl Storage {
    pub(crate) fn start<P: Partition + Send + 'static>(
        partition: P,
        history_id: u64,
        wake: impl Fn() + Send + 'static,
    ) -> Result<Self, StorageError> {
        let (sender, requests) = messaging::bounded(2);
        let (complete, replies) = messaging::bounded(2);
        let state = Arc::new(ThreadState::default());
        let shared = state.clone();
        let worker = thread::Builder::new()
            .name("watch-history".into())
            .stack_size(STACK_BYTES)
            .spawn(move || {
                let notify = NotifyOnDrop {
                    wake,
                    closed: &shared.closed,
                };
                let reply = |event| {
                    complete.try_send(event).map_err(|_| StorageError::Worker)?;
                    (notify.wake)();
                    Ok::<_, StorageError>(())
                };
                let mut history = History::open(partition, history_id, Retention::Preserve)?;
                let range = history.range()?;
                let recent = read_recent(&mut history, range)?;
                let range = history.range()?;
                let full = !range.identity_ambiguous && history.remaining_records()? == Some(0);
                // Each boot gets a new stream namespace derived from a stable
                // never-reused record ID. A boot with no commits has no stream.
                let stream_id = range.next.record_id;
                let size = history.min_scratch_bytes();
                let mut scratch = Vec::new();
                scratch
                    .try_reserve_exact(size)
                    .map_err(|_| StorageError::Workspace)?;
                scratch.resize(size, 0);
                reply(Reply::Ready {
                    range,
                    full,
                    recent,
                })?;
                while !shared.stopping.load(Ordering::Acquire) {
                    let command = match requests.wait(None) {
                        Ok(command) => command,
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(_) => return Err(StorageError::Worker),
                    };
                    if shared.stopping.load(Ordering::Acquire) {
                        break;
                    }
                    match command {
                        Command::Commit(record) => {
                            let result = history
                                .commit(
                                    RecordMeta {
                                        stream_id,
                                        first_sample: record.sequence,
                                        sample_count: 1,
                                        missing_before: record.gap,
                                        timestamp_us: record.timestamp_us,
                                        payload_format: PAYLOAD_FORMAT,
                                        payload_version: PAYLOAD_VERSION,
                                    },
                                    &record.summary.encode(),
                                    &mut scratch,
                                )
                                .and_then(|cursor| {
                                    let range = history.range()?;
                                    let full = history.remaining_records()? == Some(0);
                                    Ok((cursor, range, full))
                                });
                            reply(Reply::Commit {
                                sequence: record.sequence,
                                point: record.summary.point(),
                                result,
                            })?;
                        }
                        Command::Read(demand) => {
                            let result = read_summary(&mut history, demand.cursor);
                            reply(Reply::Read { demand, result })?;
                        }
                    }
                }
                Ok(())
            })
            .map_err(|_| StorageError::Worker)?;
        Ok(Self {
            sender: Some(sender),
            replies,
            state,
            worker: Some(worker),
            result: Ok(()),
            ready: false,
            record_pending: false,
            read_pending: false,
            retired: false,
        })
    }

    pub(crate) fn commit(&mut self, record: Scheduled) -> bool {
        if !self.ready || self.record_pending || self.retired {
            return false;
        }
        if !self
            .sender
            .as_ref()
            .is_some_and(|sender| sender.try_send(Command::Commit(record)).is_ok())
        {
            return false;
        }
        self.record_pending = true;
        true
    }

    pub(crate) fn read(&mut self, demand: HistoryDemand) -> bool {
        if !self.ready || self.read_pending || self.retired {
            return false;
        }
        if !self
            .sender
            .as_ref()
            .is_some_and(|sender| sender.try_send(Command::Read(demand)).is_ok())
        {
            return false;
        }
        self.read_pending = true;
        true
    }

    pub(crate) fn poll(&mut self) -> Option<Reply> {
        if let Ok(reply) = self.replies.try_recv() {
            match reply {
                Reply::Ready { .. } => self.ready = true,
                Reply::Commit { .. } => self.record_pending = false,
                Reply::Read { .. } => self.read_pending = false,
                Reply::Retired(_) => unreachable!("generated by owner"),
            }
            return Some(reply);
        }
        if !self.retired && self.state.closed.load(Ordering::Acquire) {
            self.retired = true;
            self.ready = false;
            return Some(Reply::Retired(
                self.join().err().unwrap_or(StorageError::Worker),
            ));
        }
        None
    }

    pub(crate) fn stop(&mut self) -> Result<(), StorageError> {
        self.close_admission();
        self.join()?;
        // The sole sender is gone; at most one admitted summary and one read
        // were drained. Retain any still-unobserved commit failure on exit.
        while let Ok(reply) = self.replies.try_recv() {
            if let Reply::Commit { result, .. } = reply {
                self.record_pending = false;
                if let Err(error) = result {
                    self.result = Err(StorageError::History(error));
                    return self.result;
                }
            }
        }
        Ok(())
    }

    fn close_admission(&mut self) {
        self.retired = true;
        self.sender.take();
    }

    fn join(&mut self) -> Result<(), StorageError> {
        if let Some(worker) = self.worker.take() {
            self.result = worker.join().unwrap_or(Err(StorageError::Worker));
        }
        self.result
    }
}

impl Drop for Storage {
    fn drop(&mut self) {
        // Normal exit joins explicitly. Unexpected owner drop still cancels
        // without freeing a partition retained by a running storage thread.
        self.state.stopping.store(true, Ordering::Release);
        self.close_admission();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{
        num::NonZeroU32,
        sync::{
            mpsc::{self, Receiver, SyncSender},
            Arc, Mutex,
        },
    };

    #[test]
    fn scheduled_summary_uses_validity_and_monotonic_gaps() {
        let start = Instant::now();
        let mut schedule = Schedule::new(start);
        let snapshot = Snapshot {
            utc_minute: Some(42),
            steps: Some(7),
            heart_rate_bpm: Some(80),
            temperature_centi_c: Some(3625),
            ..Snapshot::default()
        };
        assert!(schedule.due(start, 0, snapshot).is_none());
        let first = schedule
            .due(start + Duration::from_secs(60), 60_000_000, snapshot)
            .unwrap();
        assert_eq!((first.sequence, first.gap), (0, Gap::None));
        assert_eq!(
            first.summary.encode(),
            [15, 42, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 80, 0, 41, 14]
        );
        schedule.committed(first.sequence);
        // A missing sensor and a skipped cadence are explicit gaps, not zero steps.
        assert!(
            schedule
                .due(
                    start + Duration::from_secs(120),
                    120_000_000,
                    Snapshot::default()
                )
                .is_none()
        );
        let partial = schedule
            .due(
                start + Duration::from_secs(240),
                240_000_000,
                Snapshot {
                    heart_rate_bpm: Some(81),
                    ..Snapshot::default()
                },
            )
            .unwrap();
        assert_eq!((partial.sequence, partial.gap), (3, Gap::Known(2)));
        assert_eq!(
            partial.summary.encode(),
            [4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 81, 0, 0, 0]
        );
        assert_eq!(schedule.deadline(), start + Duration::from_secs(300));
    }

    pub(crate) struct TestGate {
        offset: Option<u32>,
        skip: usize,
        entered: SyncSender<()>,
        release: Receiver<()>,
    }
    pub(crate) struct TestNor {
        pub(crate) bytes: Arc<Mutex<Vec<u8>>>,
        pub(crate) gate: Option<TestGate>,
    }
    impl TestNor {
        fn wait_gate(&mut self, read_at: Option<u32>) {
            if let Some(gate) = &mut self.gate {
                if gate.offset != read_at {
                    return;
                }
                if gate.skip != 0 {
                    gate.skip -= 1;
                    return;
                }
                let gate = self.gate.take().unwrap();
                gate.entered.send(()).unwrap();
                gate.release.recv_timeout(Duration::from_secs(2)).unwrap();
            }
        }
    }
    impl Partition for TestNor {
        fn geometry(&self) -> flash::Geometry {
            flash::Geometry {
                capacity: 8192,
                program_size: 256,
                erase_size: 4096,
            }
        }
        fn read(&mut self, offset: u32, output: &mut [u8]) -> Result<(), flash::Error> {
            self.wait_gate(Some(offset));
            let start = offset as usize;
            output.copy_from_slice(&self.bytes.lock().unwrap()[start..start + output.len()]);
            Ok(())
        }
        fn program(&mut self, offset: u32, payload: &[u8]) -> Result<(), flash::Error> {
            let start = offset as usize;
            assert!(start.is_multiple_of(256) && payload.len().is_multiple_of(256));
            let mut bytes = self.bytes.lock().unwrap();
            let dest = &mut bytes[start..start + payload.len()];
            assert!(dest.iter().zip(payload).all(|(a, b)| *a & *b == *b));
            dest.copy_from_slice(payload);
            Ok(())
        }
        fn erase(&mut self, offset: u32, len: u32) -> Result<(), flash::Error> {
            self.wait_gate(None);
            assert!(offset.is_multiple_of(4096) && len == 4096);
            self.bytes.lock().unwrap()[offset as usize..(offset + len) as usize].fill(0xff);
            Ok(())
        }
    }
    pub(crate) fn next_reply(storage: &mut Storage, wake: &Receiver<()>) -> Reply {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(reply) = storage.poll() {
                return reply;
            }
            wake.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        }
    }
    pub(crate) fn make_summary(sequence: u64, gap: Gap) -> Scheduled {
        Scheduled {
            sequence,
            timestamp_us: 60_000_000 * (sequence + 1),
            gap,
            summary: Summary {
                utc_minute: Some(42),
                steps: Some(7),
                pulse: Some(80),
                temperature: Some(3625),
            },
        }
    }

    #[test]
    fn slow_storage_reserves_replies_and_reopens_committed_summary() {
        println!(
            "watch recent history: {} fixed bytes; storage reply: {} bytes",
            std::mem::size_of::<Recent>(),
            std::mem::size_of::<Reply>()
        );
        let mut initial = vec![0xff; 8192];
        initial[512] = 0; // Dirty unused sector: erase is necessary before commit.
        let bytes = Arc::new(Mutex::new(initial));
        let (entered, entered_wait) = mpsc::sync_channel(1);
        let (release, release_wait) = mpsc::sync_channel(1);
        let (wake, wake_wait) = mpsc::sync_channel(4);
        let signal = wake.clone();
        let mut storage = Storage::start(
            TestNor {
                bytes: bytes.clone(),
                gate: Some(TestGate {
                    offset: None,
                    skip: 0,
                    entered,
                    release: release_wait,
                }),
            },
            99,
            move || {
                let _ = signal.try_send(());
            },
        )
        .unwrap();
        let Reply::Ready {
            range, full: false, ..
        } = next_reply(&mut storage, &wake_wait)
        else {
            panic!("history ready");
        };
        let cursor = range.next;
        let demand = HistoryDemand {
            peer: NonZeroU32::new(1).unwrap(),
            id: 5,
            cursor,
            offset: 0,
        };
        assert!(storage.commit(make_summary(0, Gap::None)));
        entered_wait.recv_timeout(Duration::from_secs(1)).unwrap();
        // The owner remains free while the actual erase is stalled. One read
        // can wait behind it; the second observation/read cannot queue silently.
        assert!(!storage.commit(make_summary(1, Gap::None)));
        assert!(storage.read(demand));
        assert!(!storage.read(demand));
        release.send(()).unwrap();
        assert!(
            matches!(next_reply(&mut storage, &wake_wait), Reply::Commit { sequence: 0, result: Ok((committed, _, false)), .. } if committed == cursor)
        );
        let Reply::Read {
            demand: returned,
            result: Ok(read),
        } = next_reply(&mut storage, &wake_wait)
        else {
            panic!("committed read");
        };
        assert_eq!(returned, demand);
        assert_eq!(
            read.bytes,
            [15, 42, 0, 0, 0, 0, 0, 0, 0, 7, 0, 0, 0, 80, 0, 41, 14]
        );
        assert_eq!(read.record.meta.stream_id, 1);
        assert!(storage.commit(make_summary(2, Gap::Known(1))));
        let Reply::Commit {
            result: Ok((second, _, true)),
            ..
        } = next_reply(&mut storage, &wake_wait)
        else {
            panic!("second commit");
        };
        storage.stop().unwrap();
        let mut reopened = Storage::start(TestNor { bytes, gate: None }, 99, move || {
            let _ = wake.try_send(());
        })
        .unwrap();
        assert!(
            matches!(next_reply(&mut reopened, &wake_wait), Reply::Ready { range, full: true, recent } if range.next.record_id == 3 && recent.points == [None, None, Some(HistoryPoint { steps: Some(7), pulse: Some(80) }), Some(HistoryPoint { steps: Some(7), pulse: Some(80) })])
        );
        assert!(reopened.read(HistoryDemand {
            cursor: second,
            ..demand
        }));
        assert!(
            matches!(next_reply(&mut reopened, &wake_wait), Reply::Read { result: Ok(read), .. } if read.record.meta.missing_before == Gap::Known(1) && read.record.meta.first_sample == 2)
        );
        assert!(reopened.commit(make_summary(0, Gap::None)));
        assert!(matches!(
            next_reply(&mut reopened, &wake_wait),
            Reply::Commit {
                result: Err(recording::Error::Full),
                ..
            }
        ));
        reopened.stop().unwrap();
    }

    #[test]
    fn graceful_stop_drains_a_summary_admitted_behind_a_blocked_read() {
        let bytes = Arc::new(Mutex::new(vec![0xff; 8192]));
        let (wake, wait) = mpsc::sync_channel(4);
        let signal = wake.clone();
        let mut storage = Storage::start(
            TestNor {
                bytes: bytes.clone(),
                gate: None,
            },
            99,
            move || {
                let _ = signal.try_send(());
            },
        )
        .unwrap();
        let Reply::Ready { range, .. } = next_reply(&mut storage, &wait) else {
            panic!("ready")
        };
        assert!(storage.commit(make_summary(0, Gap::None)));
        assert!(matches!(
            next_reply(&mut storage, &wait),
            Reply::Commit { result: Ok(_), .. }
        ));
        storage.stop().unwrap();

        let (entered, wait_entered) = mpsc::sync_channel(1);
        let (release, wait_release) = mpsc::sync_channel(1);
        let signal = wake.clone();
        let mut storage = Storage::start(
            TestNor {
                bytes: bytes.clone(),
                gate: Some(TestGate {
                    offset: Some(68),
                    skip: 1,
                    entered,
                    release: wait_release,
                }),
            },
            99,
            move || {
                let _ = signal.try_send(());
            },
        )
        .unwrap();
        assert!(matches!(
            next_reply(&mut storage, &wait),
            Reply::Ready { .. }
        ));
        assert!(storage.read(HistoryDemand {
            peer: NonZeroU32::new(1).unwrap(),
            id: 1,
            cursor: range.next,
            offset: 0
        }));
        wait_entered.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(storage.commit(make_summary(0, Gap::None)));
        // Real owner close path: close admission before the queued commit can run.
        storage.close_admission();
        assert!(!storage.commit(make_summary(1, Gap::None)));
        release.send(()).unwrap();
        storage.stop().unwrap();

        let mut history =
            History::open(TestNor { bytes, gate: None }, 99, Retention::Preserve).unwrap();
        let mut payload = [0; PAYLOAD_BYTES];
        let record = history
            .read(
                Cursor {
                    history_id: 99,
                    record_id: 2,
                },
                &mut payload,
            )
            .unwrap();
        assert_eq!(record.meta.stream_id, 2);
        assert_eq!(record.meta.first_sample, 0);
        assert_eq!(payload, make_summary(0, Gap::None).summary.encode());

        let mut full = Storage::start(history.into_partition(), 99, move || {
            let _ = wake.try_send(());
        })
        .unwrap();
        assert!(matches!(
            next_reply(&mut full, &wait),
            Reply::Ready { full: true, .. }
        ));
        assert!(full.commit(make_summary(0, Gap::None)));
        assert_eq!(
            full.stop(),
            Err(StorageError::History(recording::Error::Full))
        );
        assert_eq!(
            full.stop(),
            Err(StorageError::History(recording::Error::Full))
        );
    }

    #[test]
    fn startup_failure_wakes_owner_with_retained_error() {
        let (wake, wait) = mpsc::sync_channel(1);
        let mut history = Storage::start(
            TestNor {
                bytes: Arc::new(Mutex::new(vec![0xff; 8192])),
                gate: None,
            },
            0,
            move || {
                let _ = wake.try_send(());
            },
        )
        .unwrap();
        assert_eq!(
            next_reply(&mut history, &wait),
            Reply::Retired(StorageError::History(recording::Error::InvalidRecord))
        );
        assert_eq!(
            history.stop(),
            Err(StorageError::History(recording::Error::InvalidRecord))
        );
    }
}
