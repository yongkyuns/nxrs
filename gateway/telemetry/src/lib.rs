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

/// Receive saved batches from an already admitted device. Validate the full
/// batch before writing, synchronize the archive, then return the receipt.
/// A lost receipt can result in a repeated batch after reconnection. The
/// archive retains its sequence information for its device-specific consumer.
pub fn ingest_acknowledged(
    mut input: impl Read,
    mut receipts: impl Write,
    file: &mut std::fs::File,
    max_bytes: u64,
) -> io::Result<Received> {
    use std::io::{Seek, SeekFrom};
    use telemetry::logs::archive_wire::{acknowledgement, batch_header, BATCH_BYTES, BATCH_HEADER};
    let mut stats = Received::default();
    let existing = file.seek(SeekFrom::End(0))?;
    if existing > max_bytes {
        return Err(io::ErrorKind::StorageFull.into());
    }
    let mut header = [0; BATCH_HEADER];
    let mut payload = [0; BATCH_BYTES - BATCH_HEADER];
    let mut scratch = [0; 1024];
    let mut next = None;
    loop {
        match input.read(&mut header[..1]) {
            Ok(0) => break,
            Ok(1) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
        input.read_exact(&mut header[1..])?;
        let (len, last) = batch_header(&header)?;
        input.read_exact(&mut payload[..len])?;
        if len as u64 > max_bytes - existing - stats.bytes {
            return Err(io::ErrorKind::StorageFull.into());
        }
        let mut bytes = &payload[..len];
        let mut seen = None;
        while let Some(frame) = read_frame(&mut bytes, &mut scratch)? {
            let record = decode(frame)?;
            if seen.is_some_and(|previous: u64| previous.checked_add(1) != Some(record.sequence)) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if next.is_some_and(|sequence| sequence != record.sequence) {
                stats.sequence_discontinuities += 1;
            }
            next = record.sequence.checked_add(1);
            seen = Some(record.sequence);
            match record.kind {
                Kind::Protobuf => stats.protobuf += 1,
                Kind::Syslog => stats.syslog += 1,
            }
        }
        if seen != Some(last) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        file.write_all(&payload[..len])?;
        file.sync_all()?;
        stats.bytes += len as u64;
        receipts.write_all(&acknowledgement(last))?;
        receipts.flush()?;
    }
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use telemetry::logs::Stream;

    #[test]
    fn acknowledges_only_valid_synchronized_batches() {
        use telemetry::logs::archive_wire::acknowledgement;
        let path = std::env::temp_dir().join(format!(
            "nxrs-gateway-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        let mut sender = Stream::<128>::default();
        let now = Instant::now();
        let mut frame = Vec::new();
        assert!(sender
            .offer_syslog(now, |out| {
                out[0] = 42;
                Ok(1)
            })
            .unwrap());
        sender.service(&mut frame, now).unwrap();
        let mut batch = b"NXP1".to_vec();
        batch.extend_from_slice(&(frame.len() as u32).to_le_bytes());
        batch.extend_from_slice(&0u64.to_le_bytes());
        batch.extend_from_slice(&frame);
        let mut receipts = Vec::new();
        let stats = ingest_acknowledged(
            batch.as_slice(),
            &mut receipts,
            &mut file,
            frame.len() as u64,
        )
        .unwrap();
        assert_eq!(receipts, acknowledgement(0));
        assert_eq!(stats.syslog, 1);
        assert_eq!(std::fs::read(&path).unwrap(), frame);
        receipts.clear();
        assert_eq!(
            ingest_acknowledged(
                batch.as_slice(),
                &mut receipts,
                &mut file,
                frame.len() as u64
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::StorageFull
        );
        batch[8] = 1;
        assert_eq!(
            ingest_acknowledged(batch.as_slice(), &mut receipts, &mut file, 1024)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert!(receipts.is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), frame);
        drop(file);
        std::fs::remove_file(path).unwrap();
    }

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
