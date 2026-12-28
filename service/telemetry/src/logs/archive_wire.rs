//! Bounded store-and-forward batch and durable receipt protocol.
use std::io;

pub const BATCH_BYTES: usize = 4096;
pub const BATCH_HEADER: usize = 16;
pub const ACK_BYTES: usize = 12;
pub const BATCH_MAGIC: &[u8; 4] = b"NXP1";
pub const ACK_MAGIC: &[u8; 4] = b"NXA1";
pub fn acknowledgement(sequence: u64) -> [u8; ACK_BYTES] {
    let mut bytes = [0; ACK_BYTES];
    bytes[..4].copy_from_slice(ACK_MAGIC);
    bytes[4..].copy_from_slice(&sequence.to_le_bytes());
    bytes
}

pub fn batch_header(header: &[u8; BATCH_HEADER]) -> io::Result<(usize, u64)> {
    let len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    if &header[..4] != BATCH_MAGIC || len == 0 || len > BATCH_BYTES - BATCH_HEADER {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((len, u64::from_le_bytes(header[8..].try_into().unwrap())))
}
