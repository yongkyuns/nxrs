//! Bounded MDP1 packets. All integers and IEEE float32 values are little endian.
//! CRC-32/ISO-HDLC covers the header and payload (Python `zlib.crc32`).

pub const RESET: u8 = 1;
pub const STEP: u8 = 2;
pub const STOP: u8 = 3;
pub const MAX_PAYLOAD: usize = 188;
pub const HEADER_LEN: usize = 16;
pub const MAX_FRAME: usize = HEADER_LEN + MAX_PAYLOAD + 4;
const MAGIC: &[u8; 4] = b"MDP1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    bytes: [u8; MAX_FRAME],
    len: usize,
}

impl Frame {
    pub fn new(kind: u8, session: u32, step: u32, payload: &[u8]) -> Option<Self> {
        if payload.len() > MAX_PAYLOAD {
            return None;
        }
        let mut bytes = [0; MAX_FRAME];
        bytes[..4].copy_from_slice(MAGIC);
        bytes[4] = kind;
        bytes[6..8].copy_from_slice(&(payload.len() as u16).to_le_bytes());
        bytes[8..12].copy_from_slice(&session.to_le_bytes());
        bytes[12..16].copy_from_slice(&step.to_le_bytes());
        let end = HEADER_LEN + payload.len();
        bytes[HEADER_LEN..end].copy_from_slice(payload);
        let crc = crc32(&bytes[..end]);
        bytes[end..end + 4].copy_from_slice(&crc.to_le_bytes());
        Some(Self {
            bytes,
            len: end + 4,
        })
    }

    pub fn kind(&self) -> u8 {
        self.bytes[4]
    }

    pub fn session(&self) -> u32 {
        u32::from_le_bytes(self.bytes[8..12].try_into().unwrap())
    }

    pub fn step(&self) -> u32 {
        u32::from_le_bytes(self.bytes[12..16].try_into().unwrap())
    }

    pub fn payload(&self) -> &[u8] {
        &self.bytes[HEADER_LEN..self.len - 4]
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

/// Streaming recovery from boot text, damaged packets and truncated transfers.
/// Storage never grows. A bad candidate drops one byte, preserving a subsequent
/// packet even when its magic was inside that candidate's declared payload.
pub struct Decoder {
    bytes: [u8; MAX_FRAME],
    len: usize,
    discarded: u64,
}

impl Default for Decoder {
    fn default() -> Self {
        Self {
            bytes: [0; MAX_FRAME],
            len: 0,
            discarded: 0,
        }
    }
}

impl Decoder {
    fn discard(&mut self) {
        self.bytes.copy_within(1..self.len, 0);
        self.len -= 1;
        self.discarded = self.discarded.saturating_add(1);
    }

    pub fn discarded_bytes(&self) -> u64 {
        self.discarded
    }

    pub fn push(&mut self, byte: u8) -> Option<Frame> {
        if self.len == MAX_FRAME {
            self.discard();
        }
        self.bytes[self.len] = byte;
        self.len += 1;
        self.take_frame()
    }

    /// Drain complete packets retained while recovering a damaged candidate.
    pub fn take_frame(&mut self) -> Option<Frame> {
        loop {
            if self.len < 4 {
                return None;
            }
            if self.bytes[..4] != *MAGIC {
                self.discard();
                continue;
            }
            if self.len < HEADER_LEN {
                return None;
            }
            let payload = u16::from_le_bytes([self.bytes[6], self.bytes[7]]) as usize;
            if self.bytes[5] != 0 || payload > MAX_PAYLOAD {
                self.discard();
                continue;
            }
            let end = HEADER_LEN + payload;
            if self.len < end + 4 {
                return None;
            }
            let expected = u32::from_le_bytes(self.bytes[end..end + 4].try_into().unwrap());
            if crc32(&self.bytes[..end]) != expected {
                self.discard();
                continue;
            }
            let mut bytes = [0; MAX_FRAME];
            bytes[..end + 4].copy_from_slice(&self.bytes[..end + 4]);
            self.bytes.copy_within(end + 4..self.len, 0);
            self.len -= end + 4;
            return Some(Frame {
                bytes,
                len: end + 4,
            });
        }
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & 0_u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_crc_check_value() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }
}
