//! Opaque assistance packages over one caller-authenticated stream.
use super::TimeSample;
use ::gnss::aiding::{Artifact, FormatId, Product};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::time::Duration;

pub const ARTIFACT_REQUEST_BYTES: usize = 13;
pub const ARTIFACT_HEADER_BYTES: usize = 26;
/// An admission limit, not a provider response-size or orbit-coverage guarantee.
pub const MAX_ARTIFACT_BYTES: usize = 64 * 1024;
const MAGIC: &[u8; 4] = b"NXA1";
const TIME_MAGIC: &[u8; 4] = b"NXT1";
const TIME_HEADER_BYTES: usize = 17;
const CACHE_HEADER_BYTES: usize = 18;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArtifactRequest {
    pub format: FormatId,
    pub product: Product,
    /// Zero for live data; 1..255 for predicted data. Providers may support fewer windows.
    pub horizon_days: u8,
    pub max_bytes: usize,
}

impl ArtifactRequest {
    pub fn encode(&self) -> io::Result<[u8; ARTIFACT_REQUEST_BYTES]> {
        let horizon_valid = match self.product {
            Product::Live => self.horizon_days == 0,
            Product::Predicted => self.horizon_days != 0,
        };
        if !horizon_valid || self.max_bytes == 0 || self.max_bytes > MAX_ARTIFACT_BYTES {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut bytes = [0; ARTIFACT_REQUEST_BYTES];
        bytes[..4].copy_from_slice(MAGIC);
        bytes[4..8].copy_from_slice(&self.format.0);
        bytes[8] = product_byte(self.product);
        bytes[9] = self.horizon_days;
        bytes[10..].copy_from_slice(&(self.max_bytes as u32).to_be_bytes()[1..]);
        Ok(bytes)
    }

    /// Validate the envelope before allocating its body. The UTC sample is the
    /// relay's send time after acquisition; it does not date or validate orbits.
    pub fn decode_header(
        &self,
        bytes: &[u8; ARTIFACT_HEADER_BYTES],
    ) -> io::Result<(TimeSample, usize)> {
        self.encode()?;
        if &bytes[..4] != MAGIC
            || bytes[5..9] != self.format.0
            || bytes[9] != product_byte(self.product)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if bytes[4] != 0 {
            return Err(if bytes[10..].iter().all(|byte| *byte == 0) {
                io::ErrorKind::NotFound
            } else {
                io::ErrorKind::InvalidData
            }
            .into());
        }
        let length = u32::from_be_bytes(bytes[22..26].try_into().unwrap()) as usize;
        if length == 0 || length > self.max_bytes {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok((
            decode_time(&bytes[10..22]),
            length,
        ))
    }
}

/// A complete source acquisition, distinct from a receiver delivery result.
pub struct DownloadedAssistance {
    /// None for a time-only reply.
    pub artifact: Option<Artifact>,
    pub time: TimeSample,
    pub started_us: u64,
    pub received_us: u64,
}

pub enum AssistanceReply {
    Available(DownloadedAssistance),
    Unavailable,
}

/// One request and bounded reply; the caller owns authentication, deadline,
/// retries and stream lifetime. Drop this operation and its stream to cancel.
/// Each poll performs at most one transport operation and reads at most 1024
/// body bytes. Successful acquisition makes no receiver-acceptance claim.
pub struct AssistanceDownload {
    request: Option<ArtifactRequest>,
    encoded: [u8; ARTIFACT_REQUEST_BYTES],
    header: [u8; ARTIFACT_HEADER_BYTES],
    offset: usize,
    started_us: Option<u64>,
    stage: Stage,
}

enum Stage {
    Request,
    Flush,
    Header,
    Body { data: Vec<u8>, time: TimeSample },
    Done,
}

impl AssistanceDownload {
    /// None requests UTC only; Some requests UTC and the selected orbit product.
    pub fn new(request: Option<ArtifactRequest>) -> io::Result<Self> {
        let encoded = match request {
            Some(request) => request.encode()?,
            None => *b"NXT1\0\0\0\0\0\0\0\0\0",
        };
        Ok(Self {
            encoded,
            request,
            header: [0; ARTIFACT_HEADER_BYTES],
            offset: 0,
            started_us: None,
            stage: Stage::Request,
        })
    }

    #[inline(never)]
    pub fn poll(
        &mut self,
        stream: &mut (impl Read + Write),
        mut stamp: impl FnMut() -> u64,
    ) -> io::Result<Option<AssistanceReply>> {
        let result = self.step(stream, &mut stamp);
        if !matches!(&result, Ok(None)) {
            self.stage = Stage::Done;
        }
        result
    }

    fn step(
        &mut self,
        stream: &mut (impl Read + Write),
        stamp: &mut impl FnMut() -> u64,
    ) -> io::Result<Option<AssistanceReply>> {
        match &mut self.stage {
            Stage::Request => {
                // TLS may emit ciphertext before returning WouldBlock.
                self.started_us.get_or_insert_with(&mut *stamp);
                match stream.write(&self.encoded[self.offset..]) {
                    Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                    Ok(count) => self.offset += count,
                    Err(error) if retry(&error) => {}
                    Err(error) => return Err(error),
                }
                if self.offset == self.encoded.len() {
                    self.offset = 0;
                    self.stage = Stage::Flush;
                }
            }
            Stage::Flush => match stream.flush() {
                Ok(()) => self.stage = Stage::Header,
                Err(error) if retry(&error) => {}
                Err(error) => return Err(error),
            },
            Stage::Header => {
                let length = if self.request.is_some() {
                    ARTIFACT_HEADER_BYTES
                } else {
                    TIME_HEADER_BYTES
                };
                self.offset += read_once(stream, &mut self.header[self.offset..length])?;
                if self.offset == length {
                    if let Some(request) = self.request {
                        let (time, length) = request.decode_header(&self.header)?;
                        let data = allocate_body(length)?;
                        self.offset = 0;
                        self.stage = Stage::Body { data, time };
                    } else {
                        let bytes = &self.header[..TIME_HEADER_BYTES];
                        if &bytes[..4] != TIME_MAGIC {
                            return Err(io::ErrorKind::InvalidData.into());
                        }
                        return Ok(Some(match bytes[4] {
                            0 => AssistanceReply::Available(DownloadedAssistance {
                                artifact: None,
                                time: decode_time(&bytes[5..17]),
                                started_us: self.started_us.unwrap(),
                                received_us: stamp(),
                            }),
                            1 if bytes[5..].iter().all(|byte| *byte == 0) => {
                                AssistanceReply::Unavailable
                            }
                            _ => return Err(io::ErrorKind::InvalidData.into()),
                        }));
                    }
                }
            }
            Stage::Body { data, time } => {
                let end = data.len().min(self.offset + 1024);
                self.offset += read_once(stream, &mut data[self.offset..end])?;
                if self.offset == data.len() {
                    let request = self.request.expect("orbital response");
                    return Ok(Some(AssistanceReply::Available(DownloadedAssistance {
                        artifact: Some(Artifact {
                            format: request.format,
                            product: request.product,
                            data: std::mem::take(data).into_boxed_slice(),
                        }),
                        time: *time,
                        started_us: self.started_us.unwrap(),
                        received_us: stamp(),
                    })));
                }
            }
            Stage::Done => return Err(io::ErrorKind::InvalidInput.into()),
        }
        Ok(None)
    }
}

// The shared twelve-byte UTC field follows each protocol's validated prefix.
fn decode_time(bytes: &[u8]) -> TimeSample {
    TimeSample {
        unix_time_ms: i64::from_be_bytes(bytes[..8].try_into().unwrap()),
        uncertainty: Duration::from_millis(u64::from(u32::from_be_bytes(
            bytes[8..12].try_into().unwrap(),
        ))),
    }
}

// Both readers have checked their length bounds before allocating.
fn allocate_body(length: usize) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    data.try_reserve_exact(length)
        .map_err(|_| io::ErrorKind::OutOfMemory)?;
    data.resize(length, 0);
    Ok(data)
}

fn retry(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

fn read_once(stream: &mut impl Read, bytes: &mut [u8]) -> io::Result<usize> {
    match stream.read(bytes) {
        Ok(0) => Err(io::ErrorKind::UnexpectedEof.into()),
        Ok(count) => Ok(count),
        Err(error) if retry(&error) => Ok(0),
        Err(error) => Err(error),
    }
}

fn product_byte(product: Product) -> u8 {
    match product {
        Product::Live => 0,
        Product::Predicted => 1,
    }
}

/// One explicitly configured predicted package, with bounded length and CRC32.
/// This cache proves record integrity/compatibility, not horizon coverage or
/// freshness. The consumer must supply fresh TimeAid for driver-side selection.
/// File I/O is synchronous; the caller owns its scheduling and storage path.
/// The caller reserves `<path>.part` for this cache and serializes writers,
/// including saves through separate handles or processes using the same path.
pub struct ArtifactCache {
    path: PathBuf,
    max_bytes: usize,
}

impl ArtifactCache {
    pub fn new(path: impl Into<PathBuf>, max_bytes: usize) -> io::Result<Self> {
        let path = path.into();
        if max_bytes == 0 || max_bytes > MAX_ARTIFACT_BYTES || path.file_name().is_none() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self { path, max_bytes })
    }

    /// Publish only after a complete write and file sync. A failed replacement
    /// preserves the old record. Rename/sync semantics depend on the filesystem;
    /// this does not claim power-loss durability or secure storage.
    #[inline(never)]
    pub fn save(&mut self, artifact: &Artifact) -> io::Result<()> {
        if artifact.product != Product::Predicted
            || artifact.data.is_empty()
            || artifact.data.len() > self.max_bytes
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut header = [0; CACHE_HEADER_BYTES];
        header[..5].copy_from_slice(b"NXAC\x01");
        header[5..9].copy_from_slice(&artifact.format.0);
        header[9] = product_byte(artifact.product);
        header[10..14].copy_from_slice(&(artifact.data.len() as u32).to_be_bytes());
        let checksum = crc32(header[..14].iter().chain(artifact.data.iter()).copied());
        header[14..].copy_from_slice(&checksum.to_be_bytes());
        let mut temporary = self.path.as_os_str().to_os_string();
        temporary.push(".part");
        let temporary = PathBuf::from(temporary);
        // The sole writer may recover an interrupted save after a cold restart.
        // Never touch the published record until the replacement is complete.
        match fs::remove_file(&temporary) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        let result = (|| {
            file.write_all(&header)?;
            file.write_all(&artifact.data)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temporary, &self.path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }

    #[inline(never)]
    pub fn load(&self, request: &ArtifactRequest) -> io::Result<Artifact> {
        request.encode()?;
        if request.product != Product::Predicted {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut file = File::open(&self.path)?;
        let mut header = [0; CACHE_HEADER_BYTES];
        file.read_exact(&mut header)?;
        if &header[..5] != b"NXAC\x01"
            || header[5..9] != request.format.0
            || header[9] != product_byte(request.product)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let length = u32::from_be_bytes(header[10..14].try_into().unwrap()) as usize;
        if length == 0 || length > self.max_bytes.min(request.max_bytes) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut data = allocate_body(length)?;
        file.read_exact(&mut data)?;
        if file.read(&mut [0; 1])? != 0
            || crc32(header[..14].iter().chain(data.iter()).copied())
                != u32::from_be_bytes(header[14..18].try_into().unwrap())
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Artifact {
            format: request.format,
            product: request.product,
            data: data.into_boxed_slice(),
        })
    }
}

fn crc32(bytes: impl Iterator<Item = u8>) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}

#[cfg(test)]
#[path = "artifact_tests.rs"]
mod tests;
