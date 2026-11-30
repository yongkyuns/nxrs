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
            TimeSample {
                unix_time_ms: i64::from_be_bytes(bytes[10..18].try_into().unwrap()),
                uncertainty: Duration::from_millis(u64::from(u32::from_be_bytes(
                    bytes[18..22].try_into().unwrap(),
                ))),
            },
            length,
        ))
    }
}

/// A complete source acquisition, distinct from a receiver delivery result.
pub struct DownloadedArtifact {
    pub artifact: Artifact,
    pub time: TimeSample,
    pub started_us: u64,
    pub received_us: u64,
}

/// One request and bounded reply; the caller owns authentication, deadline,
/// retries and stream lifetime. Drop this operation and its stream to cancel.
/// Each poll performs at most one transport operation and reads at most 1024
/// body bytes. Successful acquisition makes no receiver-acceptance claim.
pub struct ArtifactDownload {
    request: ArtifactRequest,
    encoded: [u8; ARTIFACT_REQUEST_BYTES],
    written: usize,
    flushed: bool,
    header: [u8; ARTIFACT_HEADER_BYTES],
    header_read: usize,
    body: Option<Vec<u8>>,
    body_read: usize,
    time: Option<TimeSample>,
    started_us: Option<u64>,
    terminal: bool,
}

impl ArtifactDownload {
    pub fn new(request: ArtifactRequest) -> io::Result<Self> {
        Ok(Self {
            encoded: request.encode()?,
            request,
            written: 0,
            flushed: false,
            header: [0; ARTIFACT_HEADER_BYTES],
            header_read: 0,
            body: None,
            body_read: 0,
            time: None,
            started_us: None,
            terminal: false,
        })
    }

    #[inline(never)]
    pub fn poll(
        &mut self,
        stream: &mut (impl Read + Write),
        mut stamp: impl FnMut() -> u64,
    ) -> io::Result<Option<DownloadedArtifact>> {
        if self.terminal {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let result = self.step(stream, &mut stamp);
        if !matches!(&result, Ok(None)) {
            self.terminal = true;
            self.body = None;
        }
        result
    }

    fn step(
        &mut self,
        stream: &mut (impl Read + Write),
        stamp: &mut impl FnMut() -> u64,
    ) -> io::Result<Option<DownloadedArtifact>> {
        if self.written < self.encoded.len() {
            // TLS may emit ciphertext before returning WouldBlock.
            self.started_us.get_or_insert_with(&mut *stamp);
            match stream.write(&self.encoded[self.written..]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(count) => self.written += count,
                Err(error) if retry(&error) => {}
                Err(error) => return Err(error),
            }
            return Ok(None);
        }
        if !self.flushed {
            match stream.flush() {
                Ok(()) => self.flushed = true,
                Err(error) if retry(&error) => {}
                Err(error) => return Err(error),
            }
            return Ok(None);
        }
        if self.header_read < self.header.len() {
            self.header_read += read_once(stream, &mut self.header[self.header_read..])?;
            if self.header_read == self.header.len() {
                let (time, length) = self.request.decode_header(&self.header)?;
                let mut body = Vec::new();
                body.try_reserve_exact(length)
                    .map_err(|_| io::ErrorKind::OutOfMemory)?;
                body.resize(length, 0);
                self.body = Some(body);
                self.time = Some(time);
            }
            return Ok(None);
        }
        let body = self.body.as_mut().unwrap();
        let end = body.len().min(self.body_read + 1024);
        self.body_read += read_once(stream, &mut body[self.body_read..end])?;
        if self.body_read != body.len() {
            return Ok(None);
        }
        Ok(Some(DownloadedArtifact {
            artifact: Artifact {
                format: self.request.format,
                product: self.request.product,
                data: self.body.take().unwrap().into_boxed_slice(),
            },
            time: self.time.unwrap(),
            started_us: self.started_us.unwrap(),
            received_us: stamp(),
        }))
    }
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
        let mut data = Vec::new();
        data.try_reserve_exact(length)
            .map_err(|_| io::ErrorKind::OutOfMemory)?;
        data.resize(length, 0);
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
