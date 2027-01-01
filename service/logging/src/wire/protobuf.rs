//! Versioned binary frame carrying the same native diagnostic bytes as JSON.
#[rustfmt::skip]
#[allow(dead_code, non_snake_case, non_camel_case_types, unused_parens, unused_variables, unused_imports)]
mod generated {
    include!(concat!(env!("OUT_DIR"), "/messages.rs"));
}

use super::{SYSLOG_CHUNK_BYTES, read_chunk};
use arrayvec::ArrayVec;
use generated::nxrs_::logging_::v1_::LogChunk;
use micropb::{MessageEncode, PbEncoder};
use std::io;

// The common telemetry stream uses a tag, version and little-endian payload
// length for binary messages, allowing JSON summaries to share the stream.
/// Tag identifying the Protobuf log record encoding.
pub const PROTOBUF_TAG: u8 = 0xa8;
/// Supported version of the Protobuf log framing.
pub const PROTOBUF_VERSION: u8 = 1;
/// Length of the Protobuf log frame header in bytes.
pub const PROTOBUF_HEADER_BYTES: usize = 4;
// Sequence tag + 10-byte varint, data tag + one-byte length + data. The native
// loss field is absent because RAMLOG cannot report its overwrite count.
/// Maximum supported encoded Protobuf log frame size in bytes.
pub const PROTOBUF_MAX_BYTES: usize = PROTOBUF_HEADER_BYTES + 11 + 2 + SYSLOG_CHUNK_BYTES;

/// Read one chunk and encode directly into a bounded binary frame. Check the
/// destination capacity before consuming any native bytes.
pub fn protobuf_frame<const N: usize>(
    sequence: u64,
    read: impl FnOnce(&mut [u8]) -> io::Result<usize>,
) -> io::Result<Option<ArrayVec<u8, N>>> {
    if N < PROTOBUF_MAX_BYTES {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut data = ArrayVec::from([0_u8; SYSLOG_CHUNK_BYTES]);
    let Some(count) = read_chunk(data.as_mut_slice(), read)? else {
        return Ok(None);
    };
    data.truncate(count);
    let chunk = LogChunk {
        sequence: Some(sequence),
        data: Some(data),
        lost_bytes: None,
    };
    let length = chunk.compute_size() as u16;
    let mut frame = ArrayVec::<u8, N>::new();
    let [low, high] = length.to_le_bytes();
    frame
        .try_extend_from_slice(&[PROTOBUF_TAG, PROTOBUF_VERSION, low, high])
        .map_err(|_| io::ErrorKind::InvalidData)?;
    let mut encoder = PbEncoder::new(frame);
    chunk
        .encode(&mut encoder)
        .map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(Some(encoder.into_writer()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_standard_protobuf_bytes_and_preserves_native_loss() {
        // Independent Protobuf fixture: required sequence zero, arbitrary bytes,
        // absent loss count. The length prefix describes only the message.
        let frame = protobuf_frame::<PROTOBUF_MAX_BYTES>(0, |out| {
            out[..4].copy_from_slice(&[0, 0xff, b'\n', 0xc3]);
            Ok(4)
        })
        .unwrap()
        .unwrap();
        assert_eq!(
            frame.as_slice(),
            &[0xa8, 1, 8, 0, 8, 0, 18, 4, 0, 0xff, b'\n', 0xc3]
        );
        let full = protobuf_frame::<PROTOBUF_MAX_BYTES>(u64::MAX, |out| {
            out.fill(0xff);
            Ok(out.len())
        })
        .unwrap()
        .unwrap();
        assert_eq!(full.len(), PROTOBUF_MAX_BYTES);
        assert_eq!(
            &full[PROTOBUF_HEADER_BYTES + 11..PROTOBUF_HEADER_BYTES + 13],
            &[18, 96]
        );
    }

    #[test]
    fn admission_does_not_consume_data_on_insufficient_capacity() {
        assert_eq!(
            protobuf_frame::<112>(1, |_| panic!("must not read"))
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(protobuf_frame::<113>(1, |_| Ok(0)).unwrap().is_none());
        assert!(
            protobuf_frame::<113>(1, |_| Err(io::ErrorKind::WouldBlock.into()))
                .unwrap()
                .is_none()
        );
        assert_eq!(
            protobuf_frame::<113>(1, |_| Ok(97)).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
