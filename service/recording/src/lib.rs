//! Record bounded batches on a dedicated raw NOR flash partition.
//!
//! [`History::open`] recovers the record range by scanning the partition.
//! [`History::commit`] appends an opaque payload with source metadata and
//! [`History::read`] retrieves a validated record by cursor. Choose a
//! [`Retention`] policy to preserve records or recycle old sectors.
//!
//! The caller supplies scratch and output buffers and owns the storage
//! execution context. The service creates no worker or queue. Recovery,
//! reads, writes, and erases can block on the partition. Use a distinct
//! nonzero history ID after explicitly formatting storage.
#![forbid(unsafe_code)]

mod format;

use flash::{Geometry, Partition};
use format::{Footer, Header, FOOTER_BYTES, HEADER_BYTES};

/// Loss immediately before the first sample of a batch, in source units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gap {
    /// The source reports continuity with no missing sample units before the batch.
    None,
    /// Exact number of missing source sample units before the batch.
    Known(u32),
    /// Continuity was lost and the missing extent is unknown.
    Unknown,
}

/// Source metadata; the product defines the payload format and sample units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordMeta {
    /// Product-defined nonzero stream identifier.
    pub stream_id: u64,
    /// Source sequence of the first sample in this batch.
    pub first_sample: u64,
    /// Nonzero number of source sample units in the batch.
    pub sample_count: u32,
    /// Continuity gap immediately before the first sample.
    pub missing_before: Gap,
    /// Monotonic observation time, in microseconds, on the source clock.
    pub timestamp_us: u64,
    /// Product-defined payload format identifier.
    pub payload_format: u16,
    /// Version of the selected payload format.
    pub payload_version: u16,
}

impl RecordMeta {
    fn valid(self) -> bool {
        self.stream_id != 0
            && self.sample_count != 0
            && self
                .first_sample
                .checked_add(u64::from(self.sample_count))
                .is_some()
            && match self.missing_before {
                Gap::Known(count) => {
                    count != 0 && count != u32::MAX && u64::from(count) <= self.first_sample
                }
                _ => true,
            }
    }
}

/// A position in the history; IDs begin at one and survive reopen.
/// Use a new history ID when explicitly formatting the partition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    /// Nonzero identity of the formatted recording history.
    pub history_id: u64,
    /// Monotonically increasing record identity within the history.
    pub record_id: u64,
}

/// Retained interval of recording cursors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    /// Lowest retained record cursor, inclusive.
    pub first: Cursor,
    /// Next record cursor, exclusive.
    pub next: Cursor,
    /// The highest ID cannot be established. Known records can still be read,
    /// but committing under this history identity is disabled.
    pub identity_ambiguous: bool,
}

/// A successfully read record, with exactly `len` validated bytes in the
/// caller's output buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    /// Cursor identifying the validated record.
    pub cursor: Cursor,
    /// Original source metadata stored with the payload.
    pub meta: RecordMeta,
    /// Number of valid payload bytes copied into caller output.
    pub len: usize,
}

/// Policy for recycling whole erase sectors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retention {
    /// Stop recording when all available sectors contain retained records.
    Preserve,
    /// Recycle oldest erase sectors to make room for new records.
    OverwriteOldest,
}

/// Storage mutation stage associated with an interrupted record commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WritePhase {
    /// Erase the destination sector.
    Erase,
    /// Write the record header and payload.
    Data,
    /// Program the final commit marker.
    Commit,
}

/// Validation, retention, recovery, or underlying partition error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Partition geometry cannot support the record layout.
    InvalidGeometry,
    /// Record metadata or payload violates the format contract.
    InvalidRecord,
    /// The requested cursor is invalid.
    InvalidCursor,
    /// The cursor or stored record belongs to another history identity.
    WrongHistory,
    /// The payload exceeds the usable per-record capacity.
    PayloadTooLarge,
    /// The caller's scratch buffer cannot hold one program block.
    ScratchTooSmall,
    /// The requested read needs a larger output buffer.
    BufferTooSmall {
        /// Required payload buffer length in bytes.
        required: usize,
    },
    /// Preserve policy has exhausted available record slots.
    Full,
    /// The record identifier space is exhausted.
    IdExhausted,
    /// The record has expired from the retained range.
    Expired,
    /// The cursor has not yet been committed.
    NotCommitted,
    /// No complete commit marker exists for an ID in the retained window.
    Incomplete,
    /// Record identity or payload validation failed.
    Corrupt,
    /// An interrupted or corrupt history prevents unique identity recovery.
    AmbiguousIdentity,
    /// Underlying raw flash operation failed.
    Flash(flash::Error),
    /// A mutation may have partially succeeded. Reopen before further work.
    WriteFailed {
        /// Record write stage that may have partially succeeded.
        phase: WritePhase,
        /// Native flash error reported during the mutation.
        cause: flash::Error,
    },
    /// The current owner must reopen and recover history before further work.
    NeedsReopen,
}

impl From<flash::Error> for Error {
    fn from(value: flash::Error) -> Self {
        Self::Flash(value)
    }
}

struct Layout {
    geometry: Geometry,
    slots: u32,
    footer_offset: u32,
    max_payload: usize,
}

impl Layout {
    fn new(geometry: Geometry) -> Result<Self, Error> {
        let Geometry {
            capacity,
            program_size,
            erase_size,
        } = geometry;
        if !program_size.is_power_of_two()
            || !erase_size.is_power_of_two()
            || erase_size < program_size
            || !capacity.is_multiple_of(erase_size)
            || capacity / erase_size < 2
        {
            return Err(Error::InvalidGeometry);
        }
        let footer_size = (FOOTER_BYTES as u32)
            .checked_next_multiple_of(program_size)
            .ok_or(Error::InvalidGeometry)?;
        let footer_offset = erase_size
            .checked_sub(footer_size)
            .ok_or(Error::InvalidGeometry)?;
        let max_payload = footer_offset
            .checked_sub(HEADER_BYTES as u32)
            .filter(|size| *size != 0)
            .ok_or(Error::InvalidGeometry)?;
        Ok(Self {
            geometry,
            slots: capacity / erase_size,
            footer_offset,
            max_payload: usize::try_from(max_payload).map_err(|_| Error::InvalidGeometry)?,
        })
    }

    fn slot(&self, record_id: u64) -> u32 {
        ((record_id - 1) % u64::from(self.slots)) as u32
    }

    fn offset(&self, slot: u32) -> u32 {
        slot * self.geometry.erase_size
    }
}

/// Owns a dedicated, exclusive raw partition. No allocation, worker, or
/// acquisition-facing queue is created. Call from the storage owner, since
/// sector erase, programming, and recovery scanning may block.
pub struct History<P> {
    partition: P,
    layout: Layout,
    history_id: u64,
    retention: Retention,
    /// Next ID, including any ID spent by a fully staged but uncommitted batch.
    next: u64,
    needs_reopen: bool,
    identity_ambiguous: bool,
}

impl<P: Partition> History<P> {
    /// Scan the fixed header and commit footer of every erase sector.
    ///
    /// This is a dedicated recording partition; do not supply a filesystem
    /// or a partition used by another application. Recovery never erases.
    pub fn open(partition: P, history_id: u64, retention: Retention) -> Result<Self, Error> {
        if history_id == 0 {
            return Err(Error::InvalidRecord);
        }
        let layout = Layout::new(partition.geometry())?;
        let mut history = Self {
            partition,
            layout,
            history_id,
            retention,
            next: 1,
            needs_reopen: false,
            identity_ambiguous: false,
        };
        let mut oldest = u64::MAX;
        for slot in 0..history.layout.slots {
            let (header, footer, footer_written) = history.metadata(slot)?;
            // A staged write cannot reach the footer before the header has
            // completed. A programmed footer with neither valid identity
            // copy may instead be a corrupt committed record or interrupted
            // erase. Do not guess its ID and reuse a previously exposed cursor.
            if header.is_none() && footer.is_none() && footer_written {
                history.identity_ambiguous = true;
            }
            let mut id = None;
            for cursor in [header.map(|h| h.cursor), footer.map(|f| f.cursor)]
                .into_iter()
                .flatten()
            {
                if cursor.history_id != history_id {
                    return Err(Error::WrongHistory);
                }
                if cursor.record_id == 0
                    || history.layout.slot(cursor.record_id) != slot
                    || id.is_some_and(|previous| previous != cursor.record_id)
                {
                    return Err(Error::Corrupt);
                }
                id = Some(cursor.record_id);
            }
            if let Some(id) = id {
                oldest = oldest.min(id);
                history.next = history
                    .next
                    .max(id.checked_add(1).ok_or(Error::IdExhausted)?);
            }
        }
        if oldest < history.first_id() {
            return Err(Error::Corrupt);
        }
        Ok(history)
    }

    /// Return the maximum payload length in bytes for the recovered record layout.
    pub fn max_payload_bytes(&self) -> usize {
        self.layout.max_payload
    }

    /// Minimum scratch supplied to `commit`. Larger aligned chunks reduce
    /// native program calls; the scratch is reused for header, body, footer.
    pub fn min_scratch_bytes(&self) -> usize {
        self.layout.geometry.program_size as usize
    }

    /// Remaining batch IDs before Preserve reaches Full. OverwriteOldest
    /// returns None because committing can expire older records. Staged IDs
    /// recovered after an interrupted write count as spent.
    pub fn remaining_records(&self) -> Result<Option<u32>, Error> {
        self.check_writable()?;
        match self.retention {
            Retention::Preserve => {
                let slots = u64::from(self.layout.slots);
                Ok(Some(slots.saturating_sub(self.next - 1) as u32))
            }
            Retention::OverwriteOldest if self.next == u64::MAX => Err(Error::IdExhausted),
            Retention::OverwriteOldest => Ok(None),
        }
    }

    /// Half-open window of known retained IDs. Individual reads may report
    /// Incomplete or Corrupt after an interrupted write, erase, or media fault.
    /// An ambiguous identity flags that the upper bound is uncertain.
    pub fn range(&self) -> Result<Range, Error> {
        self.check_state()?;
        Ok(Range {
            first: self.cursor(self.first_id()),
            next: self.cursor(self.next),
            identity_ambiguous: self.identity_ambiguous,
        })
    }

    fn first_id(&self) -> u64 {
        self.next
            .saturating_sub(u64::from(self.layout.slots))
            .max(1)
    }

    fn cursor(&self, record_id: u64) -> Cursor {
        Cursor {
            history_id: self.history_id,
            record_id,
        }
    }

    fn check_state(&self) -> Result<(), Error> {
        if self.needs_reopen {
            Err(Error::NeedsReopen)
        } else {
            Ok(())
        }
    }

    fn check_writable(&self) -> Result<(), Error> {
        self.check_state()?;
        if self.identity_ambiguous {
            Err(Error::AmbiguousIdentity)
        } else {
            Ok(())
        }
    }

    fn metadata(&mut self, slot: u32) -> Result<(Option<Header>, Option<Footer>, bool), Error> {
        let start = self.layout.offset(slot);
        let mut header = [0; HEADER_BYTES];
        let mut footer = [0; FOOTER_BYTES];
        self.partition.read(start, &mut header)?;
        self.partition
            .read(start + self.layout.footer_offset, &mut footer)?;
        Ok((
            Header::decode(&header),
            Footer::decode(&footer),
            footer.iter().any(|byte| *byte != 0xff),
        ))
    }

    fn erase_if_needed(&mut self, start: u32, scratch: &mut [u8]) -> Result<(), Error> {
        let size = self.layout.geometry.erase_size;
        let mut offset = 0;
        while offset < size {
            let chunk = ((size - offset) as usize).min(scratch.len());
            self.partition.read(start + offset, &mut scratch[..chunk])?;
            if scratch[..chunk].iter().any(|byte| *byte != 0xff) {
                return self
                    .partition
                    .erase(start, size)
                    .map_err(|cause| Error::WriteFailed {
                        phase: WritePhase::Erase,
                        cause,
                    });
            }
            offset += chunk as u32;
        }
        Ok(())
    }

    /// Program one complete batch and its commit footer, in that order.
    ///
    /// This call is synchronous. On success the raw NOR provider has confirmed
    /// the data and final footer writes. Caller retains payload/scratch
    /// ownership; no buffer is queued. A flash failure requires reopening,
    /// even if the provider returned an error after completing the footer.
    /// The cursor from `range().next` before the call identifies that
    /// attempted batch after reopening, without a duplicate retry.
    pub fn commit(
        &mut self,
        meta: RecordMeta,
        payload: &[u8],
        scratch: &mut [u8],
    ) -> Result<Cursor, Error> {
        self.check_writable()?;
        if !meta.valid() || payload.is_empty() {
            return Err(Error::InvalidRecord);
        }
        if payload.len() > self.layout.max_payload {
            return Err(Error::PayloadTooLarge);
        }
        let unit = self.min_scratch_bytes();
        if scratch.len() < unit {
            return Err(Error::ScratchTooSmall);
        }
        if self.retention == Retention::Preserve && self.next > u64::from(self.layout.slots) {
            return Err(Error::Full);
        }
        let following = self.next.checked_add(1).ok_or(Error::IdExhausted)?;
        let cursor = self.cursor(self.next);
        let start = self.layout.offset(self.layout.slot(cursor.record_id));
        let header = Header::encode(cursor, meta, payload.len() as u32);
        let footer = Footer::encode(cursor, &header, payload);

        // An unused ID may still contain an interrupted program. Verify
        // the whole sector before skipping erase; header/footer alone do
        // not establish that its payload is blank.
        let result = self
            .erase_if_needed(start, scratch)
            .and_then(|()| {
                program(&mut self.partition, start, &header, payload, scratch, unit).map_err(
                    |cause| Error::WriteFailed {
                        phase: WritePhase::Data,
                        cause,
                    },
                )
            })
            .and_then(|()| {
                program(
                    &mut self.partition,
                    start + self.layout.footer_offset,
                    &footer,
                    &[],
                    scratch,
                    unit,
                )
                .map_err(|cause| Error::WriteFailed {
                    phase: WritePhase::Commit,
                    cause,
                })
            });
        if let Err(error) = result {
            self.needs_reopen = true;
            return Err(error);
        }
        self.next = following;
        Ok(cursor)
    }

    /// Copy and validate a committed batch. Discard output on any error.
    pub fn read(&mut self, cursor: Cursor, output: &mut [u8]) -> Result<Record, Error> {
        self.check_state()?;
        if cursor.history_id != self.history_id {
            return Err(Error::WrongHistory);
        }
        if cursor.record_id == 0 {
            return Err(Error::InvalidCursor);
        }
        if cursor.record_id < self.first_id() {
            return Err(Error::Expired);
        }
        if cursor.record_id >= self.next {
            return Err(if self.identity_ambiguous {
                Error::AmbiguousIdentity
            } else {
                Error::NotCommitted
            });
        }
        let slot = self.layout.slot(cursor.record_id);
        let (header, footer, footer_written) = self.metadata(slot)?;
        if header.is_none() && footer.is_none() && footer_written {
            self.identity_ambiguous = true;
            return Err(Error::AmbiguousIdentity);
        }
        let footer = footer.ok_or(Error::Incomplete)?;
        let header = header.ok_or(Error::Corrupt)?;
        if header.cursor != cursor
            || footer.cursor != cursor
            || header.checksum != footer.header_checksum
            || header.len == 0
            || header.len as usize > self.layout.max_payload
            || !header.meta.valid()
        {
            return Err(Error::Corrupt);
        }
        let len = header.len as usize;
        let bytes = output
            .get_mut(..len)
            .ok_or(Error::BufferTooSmall { required: len })?;
        self.partition
            .read(self.layout.offset(slot) + HEADER_BYTES as u32, bytes)?;
        if format::crc32(bytes) != footer.payload_checksum {
            return Err(Error::Corrupt);
        }
        Ok(Record {
            cursor,
            meta: header.meta,
            len,
        })
    }

    /// End exclusive history ownership. No queued work or implicit flush.
    pub fn into_partition(self) -> P {
        self.partition
    }
}

// Program the concatenation of two byte slices in aligned chunks, padding the
// last chunk with erased bytes. No intermediate payload allocation.
fn program(
    partition: &mut impl Partition,
    offset: u32,
    first: &[u8],
    second: &[u8],
    scratch: &mut [u8],
    unit: usize,
) -> Result<(), flash::Error> {
    let capacity = scratch.len() / unit * unit;
    let total = first.len() + second.len();
    let mut written = 0;
    while written < total {
        let useful = (total - written).min(capacity);
        let padded = useful.div_ceil(unit) * unit;
        let block = &mut scratch[..padded];
        let first_at = written.min(first.len());
        let first_count = useful.min(first.len() - first_at);
        block[..first_count].copy_from_slice(&first[first_at..first_at + first_count]);
        let second_at = written.saturating_sub(first.len());
        block[first_count..useful]
            .copy_from_slice(&second[second_at..second_at + useful - first_count]);
        block[useful..].fill(0xff);
        partition.program(offset + written as u32, block)?;
        written += useful;
    }
    Ok(())
}
