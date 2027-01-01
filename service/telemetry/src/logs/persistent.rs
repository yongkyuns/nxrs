//! A storage worker and one transferable replay buffer. Filesystem I/O never
//! runs on the communications or acquisition owner. A batch is replayed until
//! the peer acknowledges its last sequence after durable storage.
use super::{
    journal::{Cursor, Journal, CHECKSUM_BYTES},
    Stream,
};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::archive_wire::{acknowledgement, ACK_BYTES, BATCH_BYTES, BATCH_HEADER, BATCH_MAGIC};
// FAT on the two-core SIL fixture used about 7 KiB; retain additional
// headroom for the native MMCSD/SPI call path pending physical qualification.
const STACK_BYTES: usize = 12 * 1024;
const POLL: Duration = Duration::from_millis(15);
const COMMIT_INTERVAL: Duration = Duration::from_secs(1);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(10);
const STOP_TIMEOUT: Duration = Duration::from_secs(10);

struct Batch {
    bytes: [u8; BATCH_BYTES],
    len: usize,
    last: u64,
    end: Cursor,
}

impl Batch {
    fn fill<const N: usize>(
        &mut self,
        journal: &mut Journal<N>,
        cursor: &mut Cursor,
    ) -> io::Result<bool> {
        // Use the last four unused header bytes for the on-disk CRC. The
        // journal moves checked frames directly into the payload position.
        let start = BATCH_HEADER - CHECKSUM_BYTES;
        let Some((len, last)) = journal.read_batch(cursor, &mut self.bytes[start..])? else {
            return Ok(false);
        };
        self.len = BATCH_HEADER + len;
        self.last = last;
        self.bytes[..4].copy_from_slice(BATCH_MAGIC);
        self.bytes[4..8].copy_from_slice(&((self.len - BATCH_HEADER) as u32).to_le_bytes());
        self.bytes[8..BATCH_HEADER].copy_from_slice(&self.last.to_le_bytes());
        self.end = *cursor;
        Ok(true)
    }
}

#[derive(Default)]
struct Exchange {
    ready: Option<Box<Batch>>,
    returned: Option<Box<Batch>>,
}

/// Sole communications-side consumer. It retains the same batch on transport
/// replacement and returns its storage only after the peer's acknowledgement.
pub struct Replay {
    exchange: Arc<Mutex<Exchange>>,
    pending: Option<Box<Batch>>,
    sent: usize,
    ack: [u8; ACK_BYTES],
    received: usize,
    deadline: Option<Instant>,
}

impl Replay {
    /// A batch is retained until its durable receipt, including across reconnects.
    pub fn in_flight(&self) -> bool {
        self.pending.is_some()
    }

    /// Reset send and acknowledgement progress while retaining the pending archive batch.
    pub fn restart(&mut self) {
        self.sent = 0;
        self.received = 0;
        self.deadline = None;
    }

    /// Advance bounded archive transfer or acknowledgement using the supplied connection and
    /// monotonic instant.
    pub fn service(
        &mut self,
        connection: &mut (impl Read + Write),
        now: Instant,
    ) -> io::Result<bool> {
        if self.pending.is_none() {
            if let Ok(mut exchange) = self.exchange.try_lock() {
                self.pending = exchange.ready.take();
            }
        }
        let Some(batch) = self.pending.as_ref() else {
            return Ok(false);
        };
        let deadline = *self.deadline.get_or_insert(now + UPLOAD_TIMEOUT);
        if now >= deadline && self.received != ACK_BYTES {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if self.sent < batch.len {
            match connection.write(&batch.bytes[self.sent..batch.len]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(count) => self.sent += count,
                Err(error) if pending(&error) => return Ok(false),
                Err(error) => return Err(error),
            }
            if self.sent < batch.len {
                return Ok(false);
            }
        }
        if self.received < ACK_BYTES {
            match connection.flush() {
                Ok(()) => {}
                Err(error) if pending(&error) => return Ok(false),
                Err(error) => return Err(error),
            }
            match connection.read(&mut self.ack[self.received..]) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(count) => self.received += count,
                Err(error) if pending(&error) => return Ok(false),
                Err(error) => return Err(error),
            }
            if self.received != ACK_BYTES {
                return Ok(false);
            }
            if self.ack != acknowledgement(batch.last) {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        let Ok(mut exchange) = self.exchange.try_lock() else {
            return Ok(false);
        };
        exchange.returned = self.pending.take();
        drop(exchange);
        self.restart();
        Ok(true)
    }
}

fn pending(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

/// Handle to the one file owner. The caller supplies a bounded source adapter
/// (e.g. CaptureLog and SystemLogs) and stops the owner explicitly at shutdown.
pub struct Recorder {
    stop: Arc<AtomicBool>,
    task: Option<JoinHandle<io::Result<u64>>>,
}

impl Recorder {
    /// Supply a stable durable-receiver identity to enable upload. Reusing
    /// that identity resumes its checkpointed receipt after a restart.
    pub fn start<const N: usize>(
        directory: PathBuf,
        segment_bytes: u64,
        destination: Option<[u8; 32]>,
        prepare: impl FnOnce() -> io::Result<()> + Send + 'static,
        mut produce: impl FnMut(&mut Stream<N>, Instant, bool) -> io::Result<bool> + Send + 'static,
    ) -> io::Result<(Self, Option<Replay>)> {
        if N + BATCH_HEADER > BATCH_BYTES {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let upload = destination.is_some();
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = stop.clone();
        let exchange = upload.then(|| Arc::new(Mutex::new(Exchange::default())));
        let peer = exchange.clone();
        let mut spare = upload.then(|| {
            Box::new(Batch {
                bytes: [0; BATCH_BYTES],
                len: 0,
                last: 0,
                end: Cursor::default(),
            })
        });
        let task = thread::Builder::new()
            .name("telemetry-store".into())
            .stack_size(STACK_BYTES)
            .spawn(move || {
                prepare()?;
                let mut journal = match Journal::<N>::open_for(&directory, segment_bytes, || {
                    cancel.load(Ordering::Acquire)
                }) {
                    Ok(journal) => journal,
                    Err(error)
                        if error.kind() == io::ErrorKind::Interrupted
                            && cancel.load(Ordering::Acquire) =>
                    {
                        return Ok(0)
                    }
                    Err(error) => return Err(error),
                };
                let mut stream = Stream::<N>::starting_at(journal.next_sequence());
                let mut cursor = destination
                    .map(|destination| journal.replay_cursor(destination))
                    .unwrap_or_default();
                let mut next_commit = Instant::now() + COMMIT_INTERVAL;
                while !cancel.load(Ordering::Acquire) {
                    let rotated = match journal.prepare_frame(|| cancel.load(Ordering::Acquire)) {
                        Ok(rotated) => rotated,
                        Err(error)
                            if error.kind() == io::ErrorKind::Interrupted
                                && cancel.load(Ordering::Acquire) =>
                        {
                            return Ok(journal.rotated_records())
                        }
                        Err(error) => return Err(error),
                    };
                    let now = Instant::now();
                    let admitted = match produce(&mut stream, now, rotated) {
                        Ok(admitted) => admitted,
                        Err(error)
                            if error.kind() == io::ErrorKind::BrokenPipe
                                && cancel.load(Ordering::Acquire) =>
                        {
                            break;
                        }
                        Err(error) => return Err(error),
                    };
                    if admitted {
                        stream.service(&mut journal, now)?;
                    }
                    if now >= next_commit {
                        journal.commit()?;
                        next_commit = Instant::now() + COMMIT_INTERVAL;
                    }
                    if let (Some(exchange), Some(destination)) = (&peer, destination) {
                        if spare.is_none() {
                            if let Ok(mut shared) = exchange.try_lock() {
                                spare = shared.returned.take();
                            }
                            if let Some(batch) = spare.as_ref() {
                                journal.acknowledge(destination, batch.end)?;
                            }
                        }
                        // Capture takes precedence over historical upload. One
                        // chunk of replay I/O is admitted only on an idle turn.
                        if let Some(batch) = spare.as_mut().filter(|_| !admitted) {
                            let before = cursor;
                            if batch.fill(&mut journal, &mut cursor)? {
                                if let Ok(mut shared) = exchange.try_lock() {
                                    shared.ready = spare.take();
                                } else {
                                    cursor = before;
                                }
                            }
                        }
                    }
                    if !admitted {
                        thread::park_timeout(POLL);
                    }
                }
                // Drain admitted work at stop. Producer retirement can close
                // the source while this last turn runs. Preserve a committed
                // prefix and report an incomplete drain at the stop deadline.
                let drain_deadline = Instant::now() + STOP_TIMEOUT;
                let drained = loop {
                    let now = Instant::now();
                    if now >= drain_deadline {
                        break false;
                    }
                    let now = now + Duration::from_millis(100);
                    let rotated = journal.prepare_frame(|| false)?;
                    match produce(&mut stream, now, rotated) {
                        Ok(true) => {
                            stream.service(&mut journal, now)?;
                        }
                        Ok(false) => break true,
                        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => break true,
                        Err(error) => return Err(error),
                    }
                };
                journal.commit()?;
                if let (Some(exchange), Some(destination)) = (&peer, destination) {
                    let returned = exchange
                        .try_lock()
                        .ok()
                        .and_then(|mut shared| shared.returned.take());
                    if let Some(batch) = returned {
                        journal.acknowledge(destination, batch.end)?;
                    }
                    journal.checkpoint_receipt()?;
                }
                if drained {
                    Ok(journal.rotated_records())
                } else {
                    Err(io::ErrorKind::TimedOut.into())
                }
            })?;
        let replay = exchange.map(|exchange| Replay {
            exchange,
            pending: None,
            sent: 0,
            ack: [0; ACK_BYTES],
            received: 0,
            deadline: None,
        });
        Ok((
            Self {
                stop,
                task: Some(task),
            },
            replay,
        ))
    }

    /// Whether the recording worker has finished.
    pub fn is_finished(&self) -> bool {
        self.task.as_ref().is_none_or(JoinHandle::is_finished)
    }
    /// Request cancellation of the persistent logging worker.
    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::Release);
        if let Some(task) = &self.task {
            task.thread().unpark();
        }
    }
    /// Retire the journal owner within a bounded wait. A timeout retains the
    /// handle and its exclusive directory ownership for a subsequent stop.
    pub fn stop(&mut self) -> io::Result<u64> {
        self.stop_until(Instant::now() + STOP_TIMEOUT)
    }

    /// Request stop and wait until the supplied deadline. Return the number of
    /// rotated records on retirement. A timeout retains the worker handle for retry.
    pub fn stop_until(&mut self, until: Instant) -> io::Result<u64> {
        self.request_stop();
        while !self.is_finished() {
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            thread::sleep(remaining.min(Duration::from_millis(10)));
        }
        match self.task.take() {
            Some(task) => task.join().map_err(|_| io::ErrorKind::Other)?,
            None => Ok(0),
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.request_stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Link {
        sent: Vec<u8>,
        reply: io::Cursor<Vec<u8>>,
        writable: usize,
    }
    impl Write for Link {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let count = self.writable.min(bytes.len());
            if count == 0 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            self.sent.extend_from_slice(&bytes[..count]);
            self.writable -= count;
            Ok(count)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Read for Link {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            self.reply.read(bytes)
        }
    }

    #[test]
    fn stop_timeout_retains_the_owner_until_it_finishes() {
        let path = std::env::temp_dir().join(format!(
            "nxrs-replay-stop-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let (entered, ready) = std::sync::mpsc::sync_channel(0);
        let (release, released) = std::sync::mpsc::sync_channel(0);
        let (mut recorder, _) = Recorder::start::<128>(
            path.clone(),
            1024,
            None,
            move || {
                entered.send(()).unwrap();
                released.recv().unwrap();
                Ok(())
            },
            |_, _, _| Ok(false),
        )
        .unwrap();
        ready.recv().unwrap();
        assert_eq!(
            recorder.stop_until(Instant::now()).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert!(!recorder.is_finished());
        release.send(()).unwrap();
        assert_eq!(recorder.stop().unwrap(), 0);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn source_retirement_during_stop_commits_admitted_records() {
        let path = std::env::temp_dir().join(format!(
            "nxrs-replay-retire-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let (entered, ready) = std::sync::mpsc::sync_channel(0);
        let (release, released) = std::sync::mpsc::sync_channel(0);
        let mut calls = 0;
        let (mut recorder, _) = Recorder::start::<128>(
            path.clone(),
            1024,
            None,
            || Ok(()),
            move |stream, now, _| {
                calls += 1;
                if calls == 1 {
                    stream.offer_syslog(now, |bytes| {
                        bytes[0] = 1;
                        Ok(1)
                    })
                } else {
                    if calls == 2 {
                        entered.send(()).unwrap();
                        released.recv().unwrap();
                    }
                    Err(io::ErrorKind::BrokenPipe.into())
                }
            },
        )
        .unwrap();
        ready.recv().unwrap();
        recorder.request_stop();
        release.send(()).unwrap();
        recorder.stop().unwrap();
        let mut journal = Journal::<128>::open(&path, 1024).unwrap();
        assert_eq!(journal.next_sequence(), 1);
        assert!(journal
            .read(&mut Cursor::default(), &mut [0; 128])
            .unwrap()
            .is_some());
        drop(journal);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn recorder_replays_after_partial_write_and_lost_receipt() {
        let path = std::env::temp_dir().join(format!(
            "nxrs-replay-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut remaining = 3;
        let (mut recorder, replay) = Recorder::start::<128>(
            path.clone(),
            1024,
            Some([1; 32]),
            || Ok(()),
            move |stream, now, _rotated| {
                if remaining == 0 {
                    return Ok(false);
                }
                remaining -= 1;
                stream.offer_syslog(now, |out| {
                    out[0] = remaining;
                    Ok(1)
                })
            },
        )
        .unwrap();
        let mut replay = replay.unwrap();
        assert!(!replay.in_flight());
        let mut first = Link {
            sent: Vec::new(),
            reply: io::Cursor::new(Vec::new()),
            writable: 8,
        };
        let deadline = Instant::now() + Duration::from_secs(4);
        while first.sent.is_empty() {
            assert!(Instant::now() < deadline && !recorder.is_finished());
            assert!(!replay.service(&mut first, Instant::now()).unwrap());
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(first.sent.len(), 8);
        assert!(replay.in_flight());
        replay.restart();
        let mut lost = Link {
            sent: Vec::new(),
            reply: io::Cursor::new(Vec::new()),
            writable: BATCH_BYTES,
        };
        assert_eq!(
            replay
                .service(&mut lost, Instant::now())
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
        assert_eq!(&lost.sent[..8], first.sent);
        replay.restart();
        let mut healthy = Link {
            sent: Vec::new(),
            reply: io::Cursor::new(acknowledgement(2).to_vec()),
            writable: BATCH_BYTES,
        };
        // Receiving a valid receipt does not guarantee that the storage
        // worker's nonblocking buffer handoff can finish on this turn.
        let exchange = Arc::clone(&replay.exchange);
        let guard = exchange.lock().unwrap();
        assert!(!replay.service(&mut healthy, Instant::now()).unwrap());
        assert!(replay.in_flight());
        drop(guard);

        let deadline = Instant::now() + Duration::from_secs(4);
        while !replay.service(&mut healthy, Instant::now()).unwrap() {
            assert!(Instant::now() < deadline && !recorder.is_finished());
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!replay.in_flight());
        assert_eq!(healthy.sent, lost.sent);
        assert_eq!(recorder.stop().unwrap(), 0);
        let mut journal = Journal::<128>::open(&path, 1024).unwrap();
        let mut cursor = journal.replay_cursor([1; 32]);
        assert!(journal.read(&mut cursor, &mut [0; 128]).unwrap().is_none());
        let mut other = journal.replay_cursor([2; 32]);
        assert!(journal.read(&mut other, &mut [0; 128]).unwrap().is_some());
        drop(journal);
        std::fs::remove_dir_all(path).unwrap();
    }
}
