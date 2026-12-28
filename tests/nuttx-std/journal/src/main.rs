//! Physical mounted-card recovery test; writes only a new test directory.
use std::io;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;
use telemetry::logs::{
    journal::{Journal, MAX_SEGMENT_BYTES},
    Stream,
};

fn journal_recovery(directory: &Path) -> std::io::Result<()> {
    use std::io::{ErrorKind, Write};
    const SCHEMA: &str = "nxrs.qualification";
    const RECORD_BYTES: u64 = 512;
    const PER_SEGMENT: u64 = MAX_SEGMENT_BYTES / RECORD_BYTES;
    // Stop at a FAT cluster boundary (including 64 KiB clusters) so the
    // partial header extends the chain and truncation must free that cluster.
    const TAIL_BYTES: u64 = 64 * 1024;
    match std::fs::metadata(directory) {
        Ok(_) => return Err(ErrorKind::AlreadyExists.into()),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut journal = Journal::<768>::open(directory, MAX_SEGMENT_BYTES)?;
    let mut stream = Stream::<768>::default();
    for sealed in [0, 3] {
        let end = (sealed + 1) * PER_SEGMENT - TAIL_BYTES / RECORD_BYTES;
        let start = Instant::now();
        for sequence in journal.next_sequence()..end {
            let now = Instant::now();
            if !stream.offer_proto(now, SCHEMA, |payload| {
                let len = RECORD_BYTES as usize - 16 - 4 - SCHEMA.len();
                payload[..len].fill(0x5a);
                payload[..8].copy_from_slice(&sequence.to_le_bytes());
                Ok(Some(len))
            })? {
                return Err(ErrorKind::InvalidData.into());
            }
            if let Err(error) = stream.service(&mut journal, now) {
                println!("NXRS_JOURNAL_RECOVERY append_failed sequence={sequence}");
                return Err(error);
            }
        }
        journal.commit()?;
        drop(journal);
        let active = directory.join(format!("SEGMENTS/00/00/00/{sealed:02X}.NXL"));
        let length = std::fs::metadata(&active)?.len();
        if length != MAX_SEGMENT_BYTES - TAIL_BYTES {
            return Err(ErrorKind::InvalidData.into());
        }
        let mut file = std::fs::OpenOptions::new().append(true).open(&active)?;
        file.write_all(b"NXL")?;
        file.sync_all()?;
        drop(file);
        println!(
            "NXRS_JOURNAL_RECOVERY prepared_bytes={} write_ms={}",
            end * RECORD_BYTES,
            start.elapsed().as_millis()
        );
        let start = Instant::now();
        journal = Journal::<768>::open(directory, MAX_SEGMENT_BYTES)?;
        let elapsed = start.elapsed().as_millis();
        if journal.next_sequence() != end || std::fs::metadata(&active)?.len() != length {
            return Err(ErrorKind::InvalidData.into());
        }
        println!(
            "NXRS_JOURNAL_RECOVERY files={} active_bytes={length} recovery_ms={elapsed} next={end}",
            sealed + 1
        );
    }
    Ok(())
}

fn main() -> ExitCode {
    let result = std::env::args()
        .nth(1)
        .ok_or(io::ErrorKind::InvalidInput.into())
        .and_then(|directory| journal_recovery(Path::new(&directory)));
    println!("NXRS_JOURNAL_RECOVERY result={result:?}");
    if result.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
