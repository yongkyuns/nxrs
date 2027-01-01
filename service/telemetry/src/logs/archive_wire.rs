//! Bounded store-and-forward batch and durable receipt protocol.
use std::io;

/// Maximum archive batch capacity in bytes.
pub const BATCH_BYTES: usize = 4096;
/// Archive batch header length in bytes.
pub const BATCH_HEADER: usize = 16;
/// Archive acknowledgement length in bytes.
pub const ACK_BYTES: usize = 12;
/// Magic bytes identifying an archive batch.
pub const BATCH_MAGIC: &[u8; 4] = b"NXP1";
/// Magic bytes identifying a durable archive acknowledgement.
pub const ACK_MAGIC: &[u8; 4] = b"NXA1";
/// Encode the acknowledgement of a specified archive sequence.
pub fn acknowledgement(sequence: u64) -> [u8; ACK_BYTES] {
    let mut bytes = [0; ACK_BYTES];
    bytes[..4].copy_from_slice(ACK_MAGIC);
    bytes[4..].copy_from_slice(&sequence.to_le_bytes());
    bytes
}

/// Validate an archive batch header and return its payload length and sequence.
pub fn batch_header(header: &[u8; BATCH_HEADER]) -> io::Result<(usize, u64)> {
    let len = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
    if &header[..4] != BATCH_MAGIC || len == 0 || len > BATCH_BYTES - BATCH_HEADER {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((len, u64::from_le_bytes(header[8..].try_into().unwrap())))
}
