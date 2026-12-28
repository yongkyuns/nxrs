//! Receive complete generic telemetry log records from an admitted transport.
#![forbid(unsafe_code)]
use std::io::{self, Read, Write};
use telemetry::logs::{decode, read_frame, Kind};

#[derive(Debug, Default, Eq, PartialEq)]
pub struct Received {
    pub protobuf: u64,
    pub syslog: u64,
    pub sequence_discontinuities: u64,
    pub bytes: u64,
}

/// Archive framed records from an already authenticated stream, bounded by
/// the supplied byte allowance. The caller owns device identity, admission,
/// storage lifetime and connection boundaries. Unknown schemas remain opaque.
/// A truncated frame, invalid length or exhausted archive is an error.
pub fn ingest(
    mut input: impl Read,
    mut output: impl Write,
    max_bytes: u64,
) -> io::Result<Received> {
    let mut scratch = [0; 1024];
    let mut stats = Received::default();
    let mut next = None;
    while let Some(bytes) = read_frame(&mut input, &mut scratch)? {
        let record = decode(bytes)?;
        if bytes.len() as u64 > max_bytes - stats.bytes {
            return Err(io::ErrorKind::StorageFull.into());
        }
        output.write_all(bytes)?;
        stats.bytes += bytes.len() as u64;
        if next.is_some_and(|sequence| sequence != record.sequence) {
            stats.sequence_discontinuities += 1;
        }
        next = Some(record.sequence.wrapping_add(1));
        match record.kind {
            Kind::Protobuf => stats.protobuf += 1,
            Kind::Syslog => stats.syslog += 1,
        }
    }
    output.flush()?;
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use telemetry::logs::Stream;

    #[test]
    fn persists_mixed_records_and_refuses_incomplete_or_over_budget_input() {
        let mut sender = Stream::<128>::default();
        let now = Instant::now();
        let mut bytes = Vec::new();
        assert!(sender
            .offer_proto(now, "example.Message", |out| {
                out[..2].copy_from_slice(&[8, 7]);
                Ok(Some(2))
            })
            .unwrap());
        sender.service(&mut bytes, now).unwrap();
        assert!(sender
            .offer_syslog(now, |out| {
                out[..2].copy_from_slice(&[0, 255]);
                Ok(2)
            })
            .unwrap());
        sender.service(&mut bytes, now).unwrap();
        let mut archive = Vec::new();
        let stats = ingest(bytes.as_slice(), &mut archive, bytes.len() as u64).unwrap();
        assert_eq!(archive, bytes);
        assert_eq!(
            stats,
            Received {
                protobuf: 1,
                syslog: 1,
                sequence_discontinuities: 0,
                bytes: bytes.len() as u64
            }
        );
        assert_eq!(
            ingest(bytes.as_slice(), io::sink(), 1).unwrap_err().kind(),
            io::ErrorKind::StorageFull
        );
        assert_eq!(
            ingest(&bytes[..bytes.len() - 1], io::sink(), 1024)
                .unwrap_err()
                .kind(),
            io::ErrorKind::UnexpectedEof
        );
    }
}
