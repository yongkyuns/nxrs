//! Version 1 recording bytes and independent commit metadata.
use super::{Cursor, Gap, RecordMeta};

pub(super) const HEADER_BYTES: usize = 68;
pub(super) const FOOTER_BYTES: usize = 36;
const HEADER_MAGIC: &[u8; 8] = b"NXRSREC1";
const FOOTER_MAGIC: &[u8; 8] = b"NXRCMIT1";

#[derive(Clone, Copy)]
pub(super) struct Header {
    pub cursor: Cursor,
    pub meta: RecordMeta,
    pub len: u32,
    pub checksum: u32,
}

impl Header {
    pub fn encode(cursor: Cursor, meta: RecordMeta, len: u32) -> [u8; HEADER_BYTES] {
        let mut bytes = [0; HEADER_BYTES];
        bytes[..8].copy_from_slice(HEADER_MAGIC);
        bytes[8..16].copy_from_slice(&cursor.history_id.to_le_bytes());
        bytes[16..24].copy_from_slice(&cursor.record_id.to_le_bytes());
        bytes[24..32].copy_from_slice(&meta.stream_id.to_le_bytes());
        bytes[32..40].copy_from_slice(&meta.first_sample.to_le_bytes());
        bytes[40..48].copy_from_slice(&meta.timestamp_us.to_le_bytes());
        bytes[48..52].copy_from_slice(&meta.sample_count.to_le_bytes());
        let missing = match meta.missing_before {
            Gap::None => 0,
            Gap::Known(count) => count,
            Gap::Unknown => u32::MAX,
        };
        bytes[52..56].copy_from_slice(&missing.to_le_bytes());
        bytes[56..60].copy_from_slice(&len.to_le_bytes());
        bytes[60..62].copy_from_slice(&meta.payload_format.to_le_bytes());
        bytes[62..64].copy_from_slice(&meta.payload_version.to_le_bytes());
        let checksum = crc32(&bytes[..64]);
        bytes[64..].copy_from_slice(&checksum.to_le_bytes());
        bytes
    }

    pub fn decode(bytes: &[u8; HEADER_BYTES]) -> Option<Self> {
        let checksum = word32(bytes, 64);
        if &bytes[..8] != HEADER_MAGIC || crc32(&bytes[..64]) != checksum {
            return None;
        }
        Some(Self {
            cursor: cursor(bytes),
            meta: RecordMeta {
                stream_id: word64(bytes, 24),
                first_sample: word64(bytes, 32),
                timestamp_us: word64(bytes, 40),
                sample_count: word32(bytes, 48),
                missing_before: match word32(bytes, 52) {
                    0 => Gap::None,
                    u32::MAX => Gap::Unknown,
                    count => Gap::Known(count),
                },
                payload_format: u16::from_le_bytes(bytes[60..62].try_into().unwrap()),
                payload_version: u16::from_le_bytes(bytes[62..64].try_into().unwrap()),
            },
            len: word32(bytes, 56),
            checksum,
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct Footer {
    pub cursor: Cursor,
    pub header_checksum: u32,
    pub payload_checksum: u32,
}

impl Footer {
    pub fn encode(
        cursor: Cursor,
        header: &[u8; HEADER_BYTES],
        payload: &[u8],
    ) -> [u8; FOOTER_BYTES] {
        let mut bytes = [0; FOOTER_BYTES];
        bytes[..8].copy_from_slice(FOOTER_MAGIC);
        bytes[8..16].copy_from_slice(&cursor.history_id.to_le_bytes());
        bytes[16..24].copy_from_slice(&cursor.record_id.to_le_bytes());
        bytes[24..28].copy_from_slice(&header[64..68]);
        bytes[28..32].copy_from_slice(&crc32(payload).to_le_bytes());
        let checksum = crc32(&bytes[..32]);
        bytes[32..].copy_from_slice(&checksum.to_le_bytes());
        bytes
    }

    pub fn decode(bytes: &[u8; FOOTER_BYTES]) -> Option<Self> {
        if &bytes[..8] != FOOTER_MAGIC || crc32(&bytes[..32]) != word32(bytes, 32) {
            return None;
        }
        Some(Self {
            cursor: cursor(bytes),
            header_checksum: word32(bytes, 24),
            payload_checksum: word32(bytes, 28),
        })
    }
}

fn cursor(bytes: &[u8]) -> Cursor {
    Cursor {
        history_id: word64(bytes, 8),
        record_id: word64(bytes, 16),
    }
}

fn word64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

fn word32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

// CRC-32/ISO-HDLC; two table lookups per byte with 64 B of read-only data.
// This is accidental corruption detection, never authentication.
const CRC_TABLE: [u32; 16] = [
    0x00000000, 0x1db71064, 0x3b6e20c8, 0x26d930ac, 0x76dc4190, 0x6b6b51f4, 0x4db26158, 0x5005713c,
    0xedb88320, 0xf00f9344, 0xd6d6a3e8, 0xcb61b38c, 0x9b64c2b0, 0x86d3d2d4, 0xa00ae278, 0xbdbdf21c,
];

pub(super) fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(*byte);
        crc = (crc >> 4) ^ CRC_TABLE[(crc & 15) as usize];
        crc = (crc >> 4) ^ CRC_TABLE[(crc & 15) as usize];
    }
    !crc
}

#[cfg(test)]
mod tests {
    #[test]
    fn standard_crc_vector() {
        assert_eq!(super::crc32(b"123456789"), 0xcbf43926);
    }
}
