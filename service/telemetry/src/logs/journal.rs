//! A bounded rotating file journal. One storage owner performs all disk I/O.
use super::{decode, read_frame, Frame};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const CHECKSUM_BYTES: u64 = 4;

const CRC_TABLE: [u32; 16] = [
    0x00000000, 0x1db71064, 0x3b6e20c8, 0x26d930ac, 0x76dc4190, 0x6b6b51f4, 0x4db26158, 0x5005713c,
    0xedb88320, 0xf00f9344, 0xd6d6a3e8, 0xcb61b38c, 0x9b64c2b0, 0x86d3d2d4, 0xa00ae278, 0xbdbdf21c,
];

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(*byte);
        crc = (crc >> 4) ^ CRC_TABLE[(crc & 15) as usize];
        crc = (crc >> 4) ^ CRC_TABLE[(crc & 15) as usize];
    }
    !crc
}

struct Segment {
    file: File,
    first: Option<u64>,
    len: u64,
    next: u64,
}

impl Segment {
    fn open(
        path: &Path,
        limit: u64,
        active: bool,
        scratch: &mut [u8],
        cancelled: &impl Fn() -> bool,
    ) -> io::Result<Self> {
        let mut file = OpenOptions::new()
            .read(true)
            .write(active)
            .create(active)
            .truncate(false)
            .open(path)?;
        if file.metadata()?.len() > limit {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut first = None;
        let mut len = 0;
        let mut next = 0;
        loop {
            if cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let frame = match read_checked(&mut file, scratch) {
                Ok(Some(frame)) => frame,
                Ok(None) => break,
                Err(error) if active && error.kind() == io::ErrorKind::UnexpectedEof => {
                    // Only an incomplete final record is repairable. A checksum
                    // or schema failure retains the media for diagnosis.
                    file.set_len(len)?;
                    file.sync_all()?;
                    break;
                }
                Err(error) => return Err(error),
            };
            let sequence = decode(frame)?.sequence;
            if first.is_some() && sequence != next {
                return Err(io::ErrorKind::InvalidData.into());
            }
            first.get_or_insert(sequence);
            next = sequence.checked_add(1).ok_or(io::ErrorKind::InvalidData)?;
            len += frame.len() as u64 + CHECKSUM_BYTES;
        }
        Ok(Self {
            file,
            first,
            len,
            next,
        })
    }
}

fn read_checked<'a>(input: &mut impl Read, scratch: &'a mut [u8]) -> io::Result<Option<&'a [u8]>> {
    let Some(frame) = read_frame(input, scratch)? else {
        return Ok(None);
    };
    let mut checksum = [0; 4];
    input.read_exact(&mut checksum)?;
    if crc32(frame) != u32::from_le_bytes(checksum) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(frame))
}

#[derive(Clone, Copy, Default)]
pub struct Cursor {
    next: Option<u64>,
    first: Option<u64>,
    offset: u64,
}

/// Keep the active file and one previous file, each capped at `limit` bytes.
/// The stored format is NXL1 frames followed by each frame's little-endian
/// CRC32. Only a successfully synchronized prefix is eligible for replay.
/// On restart replay begins at the oldest retained record.
pub struct Journal<const N: usize> {
    active_path: PathBuf,
    previous_path: PathBuf,
    active: Option<Segment>,
    previous: Option<Segment>,
    limit: u64,
    durable: u64,
    next: u64,
    rotated: u64,
    failed: bool,
}

impl<const N: usize> Journal<N> {
    pub fn open(directory: &Path, limit: u64) -> io::Result<Self> {
        Self::open_for(directory, limit, || false)
    }

    pub(super) fn open_for(
        directory: &Path,
        limit: u64,
        cancelled: impl Fn() -> bool,
    ) -> io::Result<Self> {
        if N < super::HEADER || limit < N as u64 + CHECKSUM_BYTES {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        match fs::create_dir(directory) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let active_path = directory.join("ACTIVE.NXL");
        let previous_path = directory.join("OLD.NXL");
        let mut scratch = [0; N];
        let previous = match Segment::open(&previous_path, limit, false, &mut scratch, &cancelled) {
            Ok(segment) => Some(segment),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let active = Segment::open(&active_path, limit, true, &mut scratch, &cancelled)?;
        if let (Some(old), Some(first)) = (previous.as_ref(), active.first) {
            if old.first.is_some() && old.next != first {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        let next = if active.first.is_some() {
            active.next
        } else {
            previous.as_ref().map_or(0, |old| old.next)
        };
        let durable = active.len;
        Ok(Self {
            active_path,
            previous_path,
            active: Some(active),
            previous,
            limit,
            durable,
            next,
            rotated: 0,
            failed: false,
        })
    }

    pub fn next_sequence(&self) -> u64 {
        self.next
    }
    /// Records retired by rotation, regardless of whether they were uploaded.
    pub fn rotated_records(&self) -> u64 {
        self.rotated
    }
    pub fn uncommitted(&self) -> bool {
        self.active.as_ref().is_some_and(|s| s.len != self.durable)
    }

    /// Sync before a new prefix is eligible for delivery. Never acknowledge a
    /// successful write to the consumer before this operation completes.
    pub fn commit(&mut self) -> io::Result<()> {
        if self.failed {
            return Err(io::ErrorKind::Other.into());
        }
        let active = self.active.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        if active.len != self.durable {
            active.file.sync_all()?;
            self.durable = active.len;
        }
        Ok(())
    }

    fn rotate(&mut self) -> io::Result<()> {
        self.commit()?;
        // Close both handles before FAT rename/remove. A crash before creation
        // of the new active file leaves a complete OLD.NXL for recovery.
        let active = self.active.take().unwrap();
        let first = active.first;
        let next = active.next;
        let len = active.len;
        drop(active);
        if let Some(previous) = self.previous.take() {
            self.rotated = self
                .rotated
                .saturating_add(previous.first.map_or(0, |start| previous.next - start));
            drop(previous);
            fs::remove_file(&self.previous_path)?;
        }
        fs::rename(&self.active_path, &self.previous_path)?;
        self.previous = Some(Segment {
            file: File::open(&self.previous_path)?,
            first,
            len,
            next,
        });
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&self.active_path)?;
        self.active = Some(Segment {
            file,
            first: None,
            len: 0,
            next: self.next,
        });
        self.durable = 0;
        Ok(())
    }

    /// Reserve a full frame before asking a source to encode. Inform the source
    /// of a new segment so it can repeat any decoding metadata before data.
    pub(super) fn prepare_frame(&mut self) -> io::Result<bool> {
        if self.failed {
            return Err(io::ErrorKind::Other.into());
        }
        if self.active.as_ref().unwrap().len + N as u64 + CHECKSUM_BYTES <= self.limit {
            return Ok(false);
        }
        if let Err(error) = self.rotate() {
            self.failed = true;
            return Err(error);
        }
        Ok(true)
    }

    pub fn append(&mut self, frame: &[u8]) -> io::Result<()> {
        if self.failed {
            return Err(io::ErrorKind::Other.into());
        }
        if frame.len() > N || decode(frame)?.sequence != self.next {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let next = self.next.checked_add(1).ok_or(io::ErrorKind::InvalidData)?;
        let bytes = frame.len() as u64 + CHECKSUM_BYTES;
        let result = (|| {
            if self.active.as_ref().unwrap().len + bytes > self.limit {
                self.rotate()?;
            }
            let active = self.active.as_mut().unwrap();
            active.file.seek(SeekFrom::Start(active.len))?;
            active.file.write_all(frame)?;
            active.file.write_all(&crc32(frame).to_le_bytes())?;
            active.first.get_or_insert(self.next);
            active.len += bytes;
            active.next = next;
            self.next = next;
            Ok(())
        })();
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    /// Read at most one complete durable record. The cursor is stable across
    /// rotation because it identifies a segment by its first sequence. If the
    /// next sequence has been rotated away the next retained sequence is used.
    pub fn read(
        &mut self,
        cursor: &mut Cursor,
        scratch: &mut [u8; N],
    ) -> io::Result<Option<Frame<N>>> {
        if self.failed {
            return Err(io::ErrorKind::Other.into());
        }
        let requested = cursor.next.unwrap_or(0);
        let previous = self
            .previous
            .as_mut()
            .filter(|s| s.first.is_some() && requested < s.next);
        let (segment, end) = match previous {
            Some(segment) => {
                let len = segment.len;
                (segment, len)
            }
            // NuttX FAT caches the last sector per open file. Use the same
            // handle for active writes and replay so a subsequent commit in
            // that sector cannot leave a separate reader's cache stale.
            None => (self.active.as_mut().unwrap(), self.durable),
        };
        let Some(first) = segment.first else {
            return Ok(None);
        };
        if cursor.first != Some(first) {
            cursor.first = Some(first);
            cursor.offset = 0;
        }
        if cursor.offset >= end {
            return Ok(None);
        }
        segment.file.seek(SeekFrom::Start(cursor.offset))?;
        let Some(bytes) =
            read_checked(&mut (&mut segment.file).take(end - cursor.offset), scratch)?
        else {
            return Err(io::ErrorKind::UnexpectedEof.into());
        };
        let sequence = decode(bytes)?.sequence;
        // A rotated-out cursor moves forward. The only other cursor movement
        // is sequential, so this also catches inconsistent retained data.
        if sequence < requested {
            return Err(io::ErrorKind::InvalidData.into());
        }
        cursor.offset += bytes.len() as u64 + CHECKSUM_BYTES;
        cursor.next = sequence.checked_add(1);
        Ok(Some(Frame::from_bytes(bytes)?))
    }
}

impl<const N: usize> Write for Journal<N> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.append(bytes)?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logs::Stream;
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    #[test]
    fn rotation_commit_and_recovery() {
        assert_eq!(crc32(b"123456789"), 0xcbf43926);
        let path = std::env::temp_dir().join(format!(
            "nxrs-journal-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut journal = Journal::<128>::open(&path, 136).unwrap();
        let mut stream = Stream::<128>::default();
        let now = Instant::now();
        let mut cursor = Cursor::default();
        let mut scratch = [0; 128];
        for seq in 0..12 {
            assert!(stream
                .offer_syslog(now, |out| {
                    out[..8].fill(seq);
                    Ok(8)
                })
                .unwrap());
            stream.service(&mut journal, now).unwrap();
            if seq == 0 {
                assert!(journal.read(&mut cursor, &mut scratch).unwrap().is_none());
                journal.commit().unwrap();
                assert_eq!(
                    decode(
                        journal
                            .read(&mut cursor, &mut scratch)
                            .unwrap()
                            .unwrap()
                            .as_ref()
                    )
                    .unwrap()
                    .sequence,
                    0
                );
            }
        }
        journal.commit().unwrap();
        assert_eq!(journal.rotated_records(), 4);
        for seq in 4..12 {
            let frame = journal.read(&mut cursor, &mut scratch).unwrap().unwrap();
            assert_eq!(decode(frame.as_ref()).unwrap().sequence, seq);
        }
        assert!(journal.read(&mut cursor, &mut scratch).unwrap().is_none());
        drop(journal);
        let active = path.join("ACTIVE.NXL");
        let length = fs::metadata(&active).unwrap().len();
        OpenOptions::new()
            .append(true)
            .open(&active)
            .unwrap()
            .write_all(b"NXL")
            .unwrap();
        let journal = Journal::<128>::open(&path, 136).unwrap();
        assert_eq!(journal.next_sequence(), 12);
        assert_eq!(fs::metadata(&active).unwrap().len(), length);
        drop(journal);
        let mut damaged = OpenOptions::new().write(true).open(&active).unwrap();
        damaged.seek(SeekFrom::Start(16)).unwrap();
        damaged.write_all(&[0xff]).unwrap();
        drop(damaged);
        assert_eq!(
            Journal::<128>::open(&path, 136).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::metadata(&active).unwrap().len(), length);
        fs::remove_dir_all(path).unwrap();
    }
}
