//! Bounded, task-context compact log retention for an existing telemetry owner.
//!
//! The selected macros encode defmt RZCOBS records. They do not route through the
//! native C syslog stream. Producers serialize on a standard mutex, retain only
//! whole records, and drop the newest record if it is too large or the store is
//! full. A missing reader therefore cannot grow memory or wait for transport.
//! [`try_drain`] never waits for a producer. Send its owned batch after it returns;
//! this module performs no I/O and starts no worker.
//!
//! Logging is for ordinary tasks, never interrupt, signal, or allocator contexts.
//! A custom `Format`, `Display`, or `Debug` implementation runs while the logger is
//! acquired: it must not perform I/O, block, panic, or log recursively. A recursive
//! acquire panics. The selected backend is process-wide and cannot coexist with
//! another defmt global logger.
//!
//! Storage is fixed, but standard mutex and thread-local initialization can have
//! first-use runtime allocation costs on a target. [`initialize`] initializes the
//! calling task only; every other logging task may have its own TLS setup cost.
//! Encoding and queue operations do not allocate per record after initialization.
//! Explicit [`crate::display`] and [`crate::debug`] adapters retain core formatting
//! and inherit the wrapped formatter's allocation and execution behavior.
#![forbid(unsafe_code)]

/// Maximum size of one encoded record, including its framing bytes.
pub const MAX_RECORD_BYTES: usize = 256;
/// Store bytes, including the two-byte internal length of each retained record.
pub const STORE_BYTES: usize = 1024;
/// Maximum encoded payload bytes transferred by one drain operation.
pub const BATCH_BYTES: usize = 256;
/// Maximum number of whole records transferred by one drain operation.
pub const BATCH_RECORDS: usize = 16;

/// Exact dictionary identity supplied by the qualified firmware build.
///
/// A missing value is zero for host tests and the first identity-generation pass.
/// A production consumer must reject that unqualified value. The value is also
/// retained in the final ELF's non-loadable `.nxrs_log_identity` metadata section.
pub const IDENTITY: [u8; 32] = parse_identity(option_env!("NXRS_LOG_DICTIONARY_ID"));

const fn parse_identity(value: Option<&str>) -> [u8; 32] {
    let mut result = [0; 32];
    if let Some(value) = value {
        let bytes = value.as_bytes();
        assert!(
            bytes.len() == 64,
            "NXRS_LOG_DICTIONARY_ID must have 64 hexadecimal characters"
        );
        let mut index = 0;
        while index < result.len() {
            result[index] = (hex(bytes[index * 2]) << 4) | hex(bytes[index * 2 + 1]);
            index += 1;
        }
    }
    result
}

const fn hex(value: u8) -> u8 {
    match value {
        b'0'..=b'9' => value - b'0',
        b'a'..=b'f' => value - b'a' + 10,
        b'A'..=b'F' => value - b'A' + 10,
        _ => panic!("NXRS_LOG_DICTIONARY_ID contains a non-hexadecimal character"),
    }
}

/// An owned snapshot of complete records and the producer's cumulative loss count.
/// Record lengths partition [`Self::bytes`] in order. Once drained, the caller owns
/// delivery and must account separately for any transport or reconnect loss.
pub struct Batch {
    bytes: [u8; BATCH_BYTES],
    lengths: [u16; BATCH_RECORDS],
    len: usize,
    records: usize,
    dropped: u64,
}

impl Batch {
    pub const fn new() -> Self {
        Self {
            bytes: [0; BATCH_BYTES],
            lengths: [0; BATCH_RECORDS],
            len: 0,
            records: 0,
            dropped: 0,
        }
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    pub fn lengths(&self) -> &[u16] {
        &self.lengths[..self.records]
    }

    pub fn records(&self) -> usize {
        self.records
    }

    /// Saturating count of oversized or full-store records discarded since boot.
    /// This is a cumulative snapshot, not an amount to sum across batches.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }
}

impl Default for Batch {
    fn default() -> Self {
        Self::new()
    }
}

/// Initialize the standard mutex and this task's thread-local logger state.
/// Does not clear retained records or counters and does not install a text sink.
pub fn initialize() {
    crate::compact_adapter::initialize();
}

/// Drain the oldest complete records that fit into `batch` without waiting.
///
/// Returns `false` and leaves `batch` unchanged if the producer owns the mutex or
/// the mutex was poisoned by an unwinding panic.
/// Returns `true` after replacing it with a snapshot, which may contain no records
/// but still report an increased loss count. There is one intended telemetry
/// consumer; multiple callers would compete for destructive delivery.
pub fn try_drain(batch: &mut Batch) -> bool {
    crate::compact_adapter::try_drain(batch)
}

pub(crate) struct State {
    encoder: defmt::Encoder,
    frame: Frame,
    queue: Queue,
}

impl State {
    pub(crate) const fn new() -> Self {
        Self {
            encoder: defmt::Encoder::new(),
            frame: Frame::new(),
            queue: Queue::new(),
        }
    }

    pub(crate) fn start(&mut self) {
        self.frame.len = 0;
        self.frame.overflow = false;
        self.encoder.start_frame(|bytes| self.frame.write(bytes));
    }

    pub(crate) fn write(&mut self, bytes: &[u8]) {
        self.encoder.write(bytes, |bytes| self.frame.write(bytes));
    }

    pub(crate) fn finish(&mut self) {
        self.encoder.end_frame(|bytes| self.frame.write(bytes));
        if self.frame.overflow {
            self.queue.drop_record();
        } else {
            self.queue.push(&self.frame.bytes[..self.frame.len]);
        }
    }

    pub(crate) fn drain(&mut self, batch: &mut Batch) {
        self.queue.drain(batch);
    }
}

struct Frame {
    bytes: [u8; MAX_RECORD_BYTES],
    len: usize,
    overflow: bool,
}

impl Frame {
    const fn new() -> Self {
        Self {
            bytes: [0; MAX_RECORD_BYTES],
            len: 0,
            overflow: false,
        }
    }

    fn write(&mut self, bytes: &[u8]) {
        if self.overflow || bytes.len() > self.bytes.len() - self.len {
            self.overflow = true;
            return;
        }
        self.bytes[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
    }
}

struct Queue {
    bytes: [u8; STORE_BYTES],
    head: usize,
    len: usize,
    dropped: u64,
}

impl Queue {
    const fn new() -> Self {
        Self {
            bytes: [0; STORE_BYTES],
            head: 0,
            len: 0,
            dropped: 0,
        }
    }

    fn drop_record(&mut self) {
        self.dropped = self.dropped.saturating_add(1);
    }

    fn push(&mut self, record: &[u8]) {
        if record.len() > MAX_RECORD_BYTES || record.len() + 2 > STORE_BYTES - self.len {
            self.drop_record();
            return;
        }
        for byte in (record.len() as u16).to_le_bytes().iter().chain(record) {
            self.bytes[(self.head + self.len) % STORE_BYTES] = *byte;
            self.len += 1;
        }
    }

    fn pop(&mut self) -> u8 {
        let byte = self.bytes[self.head];
        self.head = (self.head + 1) % STORE_BYTES;
        self.len -= 1;
        byte
    }

    fn drain(&mut self, batch: &mut Batch) {
        batch.len = 0;
        batch.records = 0;
        batch.dropped = self.dropped;
        while self.len != 0 && batch.records < BATCH_RECORDS {
            let len = u16::from_le_bytes([
                self.bytes[self.head],
                self.bytes[(self.head + 1) % STORE_BYTES],
            ]) as usize;
            if len > BATCH_BYTES - batch.len {
                break;
            }
            self.pop();
            self.pop();
            batch.lengths[batch.records] = len as u16;
            batch.records += 1;
            for _ in 0..len {
                batch.bytes[batch.len] = self.pop();
                batch.len += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_oldest_records_and_counts_whole_record_loss() {
        let mut queue = Queue::new();
        for value in 0..4 {
            queue.push(&[value; MAX_RECORD_BYTES]);
        }
        let mut batch = Batch::new();
        for value in 0..3 {
            queue.drain(&mut batch);
            assert_eq!(batch.lengths(), &[MAX_RECORD_BYTES as u16]);
            assert_eq!(batch.bytes(), &[value; MAX_RECORD_BYTES]);
            assert_eq!(batch.dropped(), 1);
        }
        queue.drain(&mut batch);
        assert_eq!(batch.records(), 0);
        assert_eq!(batch.dropped(), 1);
    }

    #[test]
    fn wraps_storage_and_never_splits_a_batch_record() {
        let mut queue = Queue::new();
        let mut batch = Batch::new();
        for turn in 0..20 {
            queue.push(&[turn; 200]);
            queue.push(&[turn + 1; 80]);
            queue.drain(&mut batch);
            assert_eq!(batch.lengths(), &[200]);
            assert_eq!(batch.bytes(), &[turn; 200]);
            queue.drain(&mut batch);
            assert_eq!(batch.lengths(), &[80]);
            assert_eq!(batch.bytes(), &[turn + 1; 80]);
        }
        assert_eq!(batch.dropped(), 0);
    }

    #[test]
    fn bounds_record_count_and_saturates_loss_without_discarding_old_data() {
        let mut queue = Queue::new();
        let mut batch = Batch::new();
        for value in 0..17 {
            queue.push(&[value]);
        }
        queue.dropped = u64::MAX - 1;
        queue.push(&[0; MAX_RECORD_BYTES + 1]);
        queue.push(&[0; MAX_RECORD_BYTES + 1]);
        queue.drain(&mut batch);
        assert_eq!(batch.records(), BATCH_RECORDS);
        assert_eq!(batch.bytes(), &(0..16).collect::<Vec<_>>());
        assert_eq!(batch.dropped(), u64::MAX);
        queue.drain(&mut batch);
        assert_eq!(batch.bytes(), &[16]);
        assert_eq!(batch.dropped(), u64::MAX);
    }

    #[test]
    fn an_encoded_oversized_record_does_not_poison_the_next_frame() {
        let mut state = State::new();
        let mut batch = Batch::new();
        state.start();
        state.write(&[0x55; 512]);
        state.finish();
        state.start();
        state.write(&[1, 2, 3]);
        state.finish();
        state.drain(&mut batch);
        assert_eq!(batch.dropped(), 1);
        assert_eq!(batch.records(), 1);
        assert_eq!(batch.bytes().last(), Some(&0));
    }

    #[test]
    fn identity_is_exactly_32_bytes_or_rejected() {
        assert_eq!(parse_identity(None), [0; 32]);
        assert_eq!(
            parse_identity(Some(
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789ABCDEF"
            )),
            [
                1, 35, 69, 103, 137, 171, 205, 239, 1, 35, 69, 103, 137, 171, 205, 239, 1, 35, 69,
                103, 137, 171, 205, 239, 1, 35, 69, 103, 137, 171, 205, 239,
            ]
        );
        assert!(std::panic::catch_unwind(|| parse_identity(Some("01"))).is_err());
        assert!(std::panic::catch_unwind(|| parse_identity(Some(
            "z123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
        )))
        .is_err());
    }
}
