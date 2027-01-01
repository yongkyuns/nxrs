//! Versioned payload-independent control, live and history frame layout.
use super::{Control, Error, HistoryDemand, OfferError};
use recording::{Cursor, Gap, RecordMeta};
use std::time::{Duration, Instant};

pub(super) const HEADER: usize = 10;
/// Maximum product-owned control payload bytes.
pub const MAX_CONTROL_BYTES: usize = 64;
pub(super) const MAX_BODY: usize = 256;
pub(super) const META_BYTES: usize = 36;
pub(super) const POSITION_BYTES: usize = 20;
pub(super) const HISTORY_PREFIX: usize = POSITION_BYTES + 4 + META_BYTES;
/// Maximum live record payload bytes per wire frame.
pub const MAX_LIVE_BYTES: usize = MAX_BODY - META_BYTES;
/// Maximum payload bytes in one history response chunk.
pub const MAX_HISTORY_CHUNK_BYTES: usize = MAX_BODY - HISTORY_PREFIX;

pub(super) const CONTROL: u8 = 1;
pub(super) const RESUME: u8 = 2;
pub(super) const ACK: u8 = 3;
pub(super) const LIVE: u8 = 4;
pub(super) const RECORD: u8 = 5;
pub(super) const STATUS: u8 = 6;

const RECEIVE_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) fn header(bytes: &mut [u8], kind: u8, id: u32, len: usize) {
    bytes[..4].copy_from_slice(&[b'N', b'W', 1, kind]);
    bytes[4..6].copy_from_slice(&(len as u16).to_le_bytes());
    bytes[6..10].copy_from_slice(&id.to_le_bytes());
}

pub(super) fn metadata(output: &mut [u8], meta: RecordMeta) -> Result<(), OfferError> {
    let gap = match meta.missing_before {
        Gap::None => 0,
        Gap::Unknown => u32::MAX,
        Gap::Known(count)
            if count != 0 && count != u32::MAX && u64::from(count) <= meta.first_sample =>
        {
            count
        }
        Gap::Known(_) => return Err(OfferError::Invalid),
    };
    if meta.stream_id == 0
        || meta.sample_count == 0
        || meta
            .first_sample
            .checked_add(u64::from(meta.sample_count))
            .is_none()
    {
        return Err(OfferError::Invalid);
    }
    output[..8].copy_from_slice(&meta.stream_id.to_le_bytes());
    output[8..16].copy_from_slice(&meta.first_sample.to_le_bytes());
    output[16..24].copy_from_slice(&meta.timestamp_us.to_le_bytes());
    output[24..28].copy_from_slice(&meta.sample_count.to_le_bytes());
    output[28..32].copy_from_slice(&gap.to_le_bytes());
    output[32..34].copy_from_slice(&meta.payload_format.to_le_bytes());
    output[34..36].copy_from_slice(&meta.payload_version.to_le_bytes());
    Ok(())
}

pub(super) fn position(output: &mut [u8], demand: HistoryDemand) {
    output[..8].copy_from_slice(&demand.cursor.history_id.to_le_bytes());
    output[8..16].copy_from_slice(&demand.cursor.record_id.to_le_bytes());
    output[16..20].copy_from_slice(&demand.offset.to_le_bytes());
}

fn decode_position(bytes: &[u8]) -> Result<(Cursor, u32), Error> {
    let cursor = Cursor {
        history_id: u64::from_le_bytes(bytes[..8].try_into().unwrap()),
        record_id: u64::from_le_bytes(bytes[8..16].try_into().unwrap()),
    };
    if cursor.history_id == 0 || cursor.record_id == 0 {
        return Err(Error::InvalidFrame);
    }
    Ok((
        cursor,
        u32::from_le_bytes(bytes[16..20].try_into().unwrap()),
    ))
}

pub(super) enum Incoming {
    Control(Control),
    Resume {
        id: u32,
        cursor: Cursor,
        offset: u32,
    },
    Ack {
        id: u32,
        cursor: Cursor,
        offset: u32,
    },
}

pub(super) enum ReceiveStep {
    Blocked,
    Partial,
    Complete(Incoming),
}

pub(super) struct Receiver {
    bytes: [u8; HEADER + MAX_CONTROL_BYTES],
    len: usize,
    body_len: Option<usize>,
    deadline: Option<Instant>,
}

impl Default for Receiver {
    fn default() -> Self {
        Self {
            bytes: [0; HEADER + MAX_CONTROL_BYTES],
            len: 0,
            body_len: None,
            deadline: None,
        }
    }
}

impl Receiver {
    pub fn reset(&mut self) {
        self.bytes[..self.len].fill(0);
        self.len = 0;
        self.body_len = None;
        self.deadline = None;
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// At most one read of the remaining header or body per turn.
    pub fn step(
        &mut self,
        peer: super::Peer,
        now: Instant,
        mut read: impl FnMut(&mut [u8]) -> std::io::Result<usize>,
    ) -> Result<ReceiveStep, Error> {
        if self.deadline.is_some_and(|deadline| now >= deadline) {
            return Err(Error::Timeout);
        }
        let end = HEADER + self.body_len.unwrap_or(0);
        let count = match read(&mut self.bytes[self.len..end]) {
            Ok(0) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            Ok(count) if count <= end - self.len => count,
            Ok(_) => return Err(Error::InvalidFrame),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) =>
            {
                return Ok(ReceiveStep::Blocked)
            }
            Err(error) => return Err(error.into()),
        };
        if self.len == 0 {
            self.deadline = Some(now.checked_add(RECEIVE_TIMEOUT).ok_or(Error::Timeout)?);
        }
        self.len += count;
        if self
            .deadline
            .is_some_and(|deadline| now.max(Instant::now()) >= deadline)
        {
            return Err(Error::Timeout);
        }
        if self.body_len.is_none() && self.len == HEADER {
            let kind = self.bytes[3];
            let size = usize::from(u16::from_le_bytes(self.bytes[4..6].try_into().unwrap()));
            let id = u32::from_le_bytes(self.bytes[6..10].try_into().unwrap());
            if self.bytes[..3] != [b'N', b'W', 1]
                || id == 0
                || !match kind {
                    CONTROL => (1..=MAX_CONTROL_BYTES).contains(&size),
                    RESUME | ACK => size == POSITION_BYTES,
                    _ => false,
                }
            {
                return Err(Error::InvalidFrame);
            }
            self.body_len = Some(size);
            return Ok(ReceiveStep::Partial);
        }
        if self.body_len.is_none() || self.len != end {
            return Ok(ReceiveStep::Partial);
        }
        let kind = self.bytes[3];
        let id = u32::from_le_bytes(self.bytes[6..10].try_into().unwrap());
        let body = &self.bytes[HEADER..end];
        let incoming = match kind {
            CONTROL => {
                let mut control = Control {
                    peer,
                    id,
                    bytes: [0; MAX_CONTROL_BYTES],
                    len: body.len() as u8,
                };
                control.bytes[..body.len()].copy_from_slice(body);
                Incoming::Control(control)
            }
            RESUME | ACK => {
                let (cursor, offset) = decode_position(body)?;
                if kind == RESUME {
                    Incoming::Resume { id, cursor, offset }
                } else {
                    Incoming::Ack { id, cursor, offset }
                }
            }
            _ => return Err(Error::InvalidFrame),
        };
        self.reset();
        Ok(ReceiveStep::Complete(incoming))
    }
}
