//! Product-owned clip record formats over the reusable recording history.

use audio::{codec::ima_adpcm, SAMPLES_PER_BLOCK};
use recording::{Gap, RecordMeta};

pub const AUDIO_FORMAT: u16 = 1;
pub const END_FORMAT: u16 = 2;
pub const VERSION: u16 = 1;
pub const END_BYTES: usize = 17;
pub const MAX_BATCH_BYTES: usize = 22 * ima_adpcm::BLOCK_BYTES;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum EndReason {
    Finished = 1,
    Cancelled = 2,
    Capacity = 3,
    LowBattery = 4,
    InputLost = 5,
    FeedbackFailed = 6,
    CaptureFailed = 7,
    StorageFailed = 8,
}

/// Terminal control event, stored in stream clip_id + 1 (one event, not PCM).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClipEnd {
    pub reason: EndReason,
    pub committed_samples: u64,
    /// First sample known not to be in the retained prefix, when available.
    pub first_unavailable_sample: Option<u64>,
}

impl ClipEnd {
    pub fn encode(self) -> [u8; END_BYTES] {
        let mut bytes = [0; END_BYTES];
        bytes[..8].copy_from_slice(&self.committed_samples.to_le_bytes());
        bytes[8..16].copy_from_slice(
            &self
                .first_unavailable_sample
                .unwrap_or(u64::MAX)
                .to_le_bytes(),
        );
        bytes[16] = self.reason as u8;
        bytes
    }

    pub fn decode(bytes: &[u8; END_BYTES]) -> Option<Self> {
        let committed_samples = u64::from_le_bytes(bytes[..8].try_into().ok()?);
        let missing = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
        let reason = match bytes[16] {
            1 => EndReason::Finished,
            2 => EndReason::Cancelled,
            3 => EndReason::Capacity,
            4 => EndReason::LowBattery,
            5 => EndReason::InputLost,
            6 => EndReason::FeedbackFailed,
            7 => EndReason::CaptureFailed,
            8 => EndReason::StorageFailed,
            _ => return None,
        };
        if missing != u64::MAX && missing < committed_samples {
            return None;
        }
        Some(Self {
            reason,
            committed_samples,
            first_unavailable_sample: (missing != u64::MAX).then_some(missing),
        })
    }
}

pub(crate) fn audio_meta(clip_id: u64, first: u64, blocks: usize, timestamp_us: u64) -> RecordMeta {
    RecordMeta {
        stream_id: clip_id,
        first_sample: first,
        sample_count: (blocks * SAMPLES_PER_BLOCK) as u32,
        missing_before: Gap::None,
        timestamp_us,
        payload_format: AUDIO_FORMAT,
        payload_version: VERSION,
    }
}

pub(crate) fn end_meta(clip_id: u64, timestamp_us: u64) -> RecordMeta {
    RecordMeta {
        stream_id: clip_id + 1,
        first_sample: 0,
        sample_count: 1,
        missing_before: Gap::None,
        timestamp_us,
        payload_format: END_FORMAT,
        payload_version: VERSION,
    }
}
