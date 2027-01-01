//! Bounded diagnostic byte-stream frames for any telemetry peer.
use std::fmt::{self, Write};
use std::io;
use text::Text;

/// Maximum raw diagnostic bytes admitted by one telemetry frame. A chunk is
/// part of a best-effort byte stream, not necessarily a complete UTF-8 record.
pub const SYSLOG_CHUNK_BYTES: usize = 96;

fn read_chunk(
    bytes: &mut [u8],
    read: impl FnOnce(&mut [u8]) -> io::Result<usize>,
) -> io::Result<Option<usize>> {
    match read(bytes) {
        Ok(0) => Ok(None),
        Ok(count) if count <= bytes.len() => Ok(Some(count)),
        Ok(_) => Err(io::ErrorKind::InvalidData.into()),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(feature = "telemetry")]
mod protobuf;
#[cfg(feature = "telemetry")]
pub use protobuf::{
    protobuf_frame, PROTOBUF_HEADER_BYTES, PROTOBUF_MAX_BYTES, PROTOBUF_TAG, PROTOBUF_VERSION,
};

/// Log representation selected by the authenticated peer or configured collector.
#[cfg(feature = "telemetry")]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Encoding {
    /// JSON-encoded structured diagnostic record.
    #[default]
    Json,
    /// Protobuf-encoded structured diagnostic record.
    Protobuf,
}

/// Read once after transport admission and encode arbitrary native log bytes.
/// `sequence` identifies admitted telemetry chunks; it cannot count RAM-log
/// overruns. `lost: null` deliberately makes no lossless-retention claim.
pub fn syslog_frame<const N: usize>(
    sequence: u64,
    read: impl FnOnce(&mut [u8]) -> io::Result<usize>,
) -> io::Result<Option<Text<N>>> {
    let mut bytes = [0; SYSLOG_CHUNK_BYTES];
    let Some(count) = read_chunk(&mut bytes, read)? else {
        return Ok(None);
    };
    let mut frame = Text::new();
    let mut encode = || -> fmt::Result {
        write!(
            frame,
            "{{\"v\":1,\"kind\":\"syslog\",\"seq\":{sequence},\"lost\":null,\"hex\":\""
        )?;
        const HEX: &[u8; 16] = b"0123456789abcdef";
        for &byte in &bytes[..count] {
            frame.write_char(char::from(HEX[usize::from(byte >> 4)]))?;
            frame.write_char(char::from(HEX[usize::from(byte & 15)]))?;
        }
        frame.write_str("\"}\n")
    };
    encode().map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(Some(frame))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME_CAPACITY: usize = 288;

    #[test]
    fn syslog_chunks_preserve_arbitrary_bytes_and_report_unknown_native_loss() {
        let frame = syslog_frame::<FRAME_CAPACITY>(u64::MAX, |bytes| {
            assert_eq!(bytes.len(), 96);
            bytes[..6].copy_from_slice(&[0, 0xff, b'\n', b'"', b'\\', 0xc3]);
            Ok(6)
        })
        .unwrap()
        .unwrap();
        assert_eq!(frame.bytes(), b"{\"v\":1,\"kind\":\"syslog\",\"seq\":18446744073709551615,\"lost\":null,\"hex\":\"00ff0a225cc3\"}\n");
        let full = syslog_frame::<FRAME_CAPACITY>(u64::MAX, |bytes| {
            bytes.fill(0xff);
            Ok(bytes.len())
        })
        .unwrap()
        .unwrap();
        assert!(full.bytes().len() <= FRAME_CAPACITY);
        assert_eq!(full.bytes().len(), frame.bytes().len() + 2 * (96 - 6));
    }

    #[test]
    fn syslog_empty_interrupted_and_hard_read_failure_are_distinct() {
        assert!(syslog_frame::<288>(0, |_| Ok(0)).unwrap().is_none());
        for kind in [io::ErrorKind::WouldBlock, io::ErrorKind::Interrupted] {
            assert!(syslog_frame::<288>(0, |_| Err(kind.into()))
                .unwrap()
                .is_none());
        }
        let cause = syslog_frame::<288>(0, |_| Err(io::Error::from_raw_os_error(5)))
            .err()
            .unwrap();
        assert_eq!(cause.raw_os_error(), Some(5));
        assert_eq!(
            syslog_frame::<288>(0, |_| Ok(97)).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
