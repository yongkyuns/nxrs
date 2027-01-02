//! Durable, bounded production upload admission. The control service owns
//! tracker identity and authentication. One file contains the NXL1 records
//! of one acknowledged NXP1 batch.
use crate::metrics::{self, Metrics, Observer};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};
use telemetry::logs::{
    archive_wire::{acknowledgement, batch_header, ACK_BYTES, BATCH_BYTES, BATCH_HEADER},
    decode, read_frame,
};

const MAX_BATCHES: usize = 65_536;
const MAX_JOURNALS: usize = 64;

/// Maximum body size before decompression.
pub const MAX_UPLOAD_BYTES: usize = BATCH_BYTES;

/// Decode an optional raw DEFLATE upload into the bounded archive wire format.
pub fn decompress(body: &[u8], deflate: bool) -> io::Result<Vec<u8>> {
    if body.is_empty() || body.len() > BATCH_BYTES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if !deflate {
        return Ok(body.to_vec());
    }
    let mut decoder = flate2::Decompress::new(false);
    let mut decoded = [0; BATCH_BYTES + 1];
    let status = decoder
        .decompress(body, &mut decoded, flate2::FlushDecompress::Finish)
        .map_err(|_| io::ErrorKind::InvalidData)?;
    let size = decoder.total_out() as usize;
    if status != flate2::Status::StreamEnd
        || size > BATCH_BYTES
        || decoder.total_in() != body.len() as u64
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(decoded[..size].to_vec())
}

pub fn journal_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn validate(body: &[u8]) -> io::Result<(&[u8], u64, u64)> {
    let header: &[u8; BATCH_HEADER] = body
        .get(..BATCH_HEADER)
        .ok_or(io::ErrorKind::InvalidData)?
        .try_into()
        .unwrap();
    let (len, last) = batch_header(header)?;
    let payload = &body[BATCH_HEADER..];
    if payload.len() != len {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut scratch = [0; 1024];
    let mut input = payload;
    let mut seen = None;
    let mut first = None;
    while let Some(frame) = read_frame(&mut input, &mut scratch)? {
        let record = decode(frame)?;
        if seen.is_some_and(|previous: u64| previous.checked_add(1) != Some(record.sequence))
            || !metrics::production_record(&record)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        first.get_or_insert(record.sequence);
        seen = Some(record.sequence);
    }
    if seen != Some(last) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((payload, first.ok_or(io::ErrorKind::InvalidData)?, last))
}

/// One exclusive device archive. The caller serializes admissions for this
/// directory. Each batch is atomically committed before a receipt, and an
/// identical retry receives the same receipt without writing a second copy.
pub struct Archive {
    directory: PathBuf,
    limit: u64,
    bytes: u64,
    batches: usize,
    journals: BTreeMap<String, u64>,
    log_sequences: BTreeMap<String, u64>,
    metrics: Arc<Metrics>,
}

impl Archive {
    pub fn open(directory: &Path, limit: u64, metrics: Arc<Metrics>) -> io::Result<Self> {
        if limit == 0 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        fs::create_dir_all(directory)?;
        let mut bytes = 0u64;
        let mut batches = 0;
        let mut journals: BTreeMap<String, u64> = BTreeMap::new();
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                return Err(io::ErrorKind::InvalidData.into());
            };
            if !entry.file_type()?.is_file() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if name == "pending.part" {
                fs::remove_file(entry.path())?;
                continue;
            }
            let (journal, last) = name
                .strip_suffix(".nxl")
                .and_then(|name| name.split_once('-'))
                .filter(|(journal, last)| journal_id(journal) && last.len() == 20)
                .and_then(|(journal, last)| Some((journal, last.parse::<u64>().ok()?)))
                .ok_or(io::ErrorKind::InvalidData)?;
            let high = journals.entry(journal.to_owned()).or_insert(last);
            *high = (*high).max(last);
            if journals.len() > MAX_JOURNALS {
                return Err(io::ErrorKind::StorageFull.into());
            }
            bytes = bytes
                .checked_add(entry.metadata()?.len())
                .ok_or(io::ErrorKind::StorageFull)?;
            batches += 1;
            if batches > MAX_BATCHES || bytes > limit {
                return Err(io::ErrorKind::StorageFull.into());
            }
        }
        metrics.set_production_limits(limit, MAX_BATCHES as u64);
        metrics.set_production_storage(bytes, batches as u64);
        Ok(Self {
            directory: directory.to_path_buf(),
            limit,
            bytes,
            batches,
            journals,
            log_sequences: BTreeMap::new(),
            metrics,
        })
    }

    pub fn accept(&mut self, journal: &str, body: &[u8]) -> io::Result<[u8; ACK_BYTES]> {
        if !journal_id(journal) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (payload, first, last) = validate(body)?;
        let target = self.directory.join(format!("{journal}-{last:020}.nxl"));
        if target.exists() {
            let mut existing = Vec::new();
            File::open(&target)?
                .take(BATCH_BYTES as u64 + 1)
                .read_to_end(&mut existing)?;
            if existing != payload {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            File::open(&self.directory)?.sync_all()?;
            self.metrics.production_replay();
            return Ok(acknowledgement(last));
        }
        let previous = self.journals.get(journal).copied();
        if previous.is_some_and(|high| first <= high) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        if (previous.is_none() && self.journals.len() >= MAX_JOURNALS)
            || self.batches >= MAX_BATCHES
            || payload.len() as u64 > self.limit - self.bytes
        {
            return Err(io::ErrorKind::StorageFull.into());
        }
        let started = Instant::now();
        let pending = self.directory.join("pending.part");
        let result = (|| -> io::Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&pending)?;
            file.write_all(payload)?;
            file.sync_all()?;
            fs::rename(&pending, &target)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&pending);
            result?;
        }
        self.bytes += payload.len() as u64;
        self.batches += 1;
        self.journals.insert(journal.to_owned(), last);
        self.metrics
            .set_production_storage(self.bytes, self.batches as u64);
        File::open(&self.directory)?.sync_all()?;
        if previous.is_some_and(|high| high.checked_add(1) != Some(first)) {
            self.metrics.production_gap();
        }
        // Batch files are keyed by journal and last sequence. Duplicates never
        // reach the observer, including after process restart.
        let mut observer = Observer::new(self.metrics.clone());
        observer.durable_write(started.elapsed());
        let mut input = payload;
        let mut scratch = [0; 1024];
        while let Some(frame) = read_frame(&mut input, &mut scratch)? {
            let record = decode(frame)?;
            if let Some(sequence) = metrics::production_log_sequence(&record) {
                if self
                    .log_sequences
                    .insert(journal.to_owned(), sequence)
                    .is_some_and(|previous| previous.wrapping_add(1) != sequence)
                {
                    self.metrics.production_log_gap();
                }
            }
            observer.record(&record, frame.len());
        }
        Ok(acknowledgement(last))
    }
}
