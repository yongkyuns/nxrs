//! Phone-side record assembly at the authenticated application boundary.
use connectivity::ble::transfer::{HistoryDemand, HistoryStatus, MAX_HISTORY_CHUNK_BYTES};
use recording::{Cursor, Record};
use serde_json::{json, Value};
use std::num::NonZeroU32;

// A controlled response interval makes interruption and resume observable.
// This is a scenario clock, not a measurement of BLE throughput.
const CHUNK_INTERVAL_US: u64 = 40_000;

pub struct Chunk {
    pub record: Record,
    pub offset: usize,
    pub bytes: Vec<u8>,
}

pub fn chunk(demand: HistoryDemand, record: Record, bytes: &[u8]) -> Result<Chunk, HistoryStatus> {
    let offset = demand.offset as usize;
    if record.cursor != demand.cursor || record.len != bytes.len() {
        return Err(HistoryStatus::Corrupt);
    }
    if offset >= bytes.len() {
        return Err(HistoryStatus::InvalidOffset);
    }
    let end = (offset + MAX_HISTORY_CHUNK_BYTES).min(bytes.len());
    Ok(Chunk {
        record,
        offset,
        bytes: bytes[offset..end].to_vec(),
    })
}

#[derive(Default)]
pub struct Download {
    range: (u64, u64, u64),
    current: u64,
    record: Option<Record>,
    partial: Vec<u8>,
    received: usize,
    peer: Option<NonZeroU32>,
    request_id: u32,
    next: Option<u64>,
    status: Option<HistoryStatus>,
    interrupted: bool,
}

impl Download {
    /// Return true when starting a new exchange. An interrupted exchange can
    /// resume its exact record and offset after the owner grants the new peer.
    pub fn start(
        &mut self,
        peer: NonZeroU32,
        history: u64,
        first: u64,
        end: u64,
        now: u64,
    ) -> bool {
        if self.next.is_some() {
            return false;
        }
        let same_prefix = self.range.0 == history && self.range.1 == first && self.range.2 <= end;
        let reset =
            !same_prefix || self.current == end || self.status == Some(HistoryStatus::Corrupt);
        let request_id = if self.peer == Some(peer) {
            self.request_id + 1
        } else {
            1
        };
        if reset {
            *self = Self {
                range: (history, first, end),
                current: first,
                ..Self::default()
            };
        }
        self.range = (history, first, end);
        self.peer = Some(peer);
        self.request_id = request_id;
        self.status = None;
        self.interrupted = false;
        self.next = Some(now + CHUNK_INTERVAL_US).filter(|_| first < end);
        reset
    }

    pub fn deadline(&self) -> Option<u64> {
        self.next
    }

    pub fn request(&self) -> Option<HistoryDemand> {
        self.next?;
        Some(HistoryDemand {
            peer: self.peer?,
            id: self.request_id,
            cursor: Cursor {
                history_id: self.range.0,
                record_id: self.current,
            },
            offset: self.partial.len() as u32,
        })
    }

    pub fn accept(
        &mut self,
        response: Result<Chunk, HistoryStatus>,
        now: u64,
    ) -> Option<(Record, Vec<u8>)> {
        let Some(demand) = self.request() else {
            return None;
        };
        let response = match response {
            Ok(chunk)
                if chunk.record.cursor == demand.cursor
                    && chunk.offset == self.partial.len()
                    && !chunk.bytes.is_empty()
                    && chunk.bytes.len() <= MAX_HISTORY_CHUNK_BYTES
                    && chunk.offset + chunk.bytes.len() <= chunk.record.len
                    && self.record.is_none_or(|record| record == chunk.record) =>
            {
                chunk
            }
            Ok(_) => {
                self.fail(HistoryStatus::Corrupt);
                return None;
            }
            Err(status) => {
                self.fail(status);
                return None;
            }
        };
        self.record = Some(response.record);
        self.received += response.bytes.len();
        self.partial.extend(response.bytes);
        self.next = Some(now + CHUNK_INTERVAL_US);
        if self.partial.len() != response.record.len {
            return None;
        }
        self.current += 1;
        self.request_id += 1;
        if self.current == self.range.2 {
            self.next = None;
        }
        self.record = None;
        Some((response.record, std::mem::take(&mut self.partial)))
    }

    pub fn fail(&mut self, status: HistoryStatus) {
        self.status = Some(status);
        self.next = None;
    }

    pub fn interrupt(&mut self) {
        self.interrupted |= self.next.take().is_some();
    }

    pub fn first_record_id(&self) -> u64 {
        self.range.1
    }

    pub fn complete(&self) -> bool {
        self.range.1 != self.range.2 && self.current == self.range.2 && self.status.is_none()
    }

    pub fn message(&self) -> String {
        if let Some(status) = self.status {
            format!("History: {status:?}")
        } else if self.next.is_some() {
            "Receiving".into()
        } else if self.interrupted {
            "Interrupted — grant access again".into()
        } else if self.complete() {
            "Complete".into()
        } else {
            "Ready".into()
        }
    }

    pub fn view(&self) -> Value {
        json!({
            "state": self.message(),
            "received_bytes": self.received,
            "records": self.current.saturating_sub(self.range.1),
            "total_records": self.range.2.saturating_sub(self.range.1),
            "offset": self.partial.len(),
            "record_bytes": self.record.map_or(0, |record| record.len),
            "active": self.next.is_some(),
        })
    }
}
