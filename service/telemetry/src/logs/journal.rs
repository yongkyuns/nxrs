//! A capacity-limited journal with bounded startup recovery. One owner performs all file I/O.
use super::{decode, frame_length, read_frame, Frame, HEADER};
use storage::Space;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Maximum on-disk segment length in bytes.
pub const MAX_SEGMENT_BYTES: u64 = 2 * 1024 * 1024;
const LEGACY_MAX_BYTES: u64 = 1024 * 1024 * 1024;
pub(super) const CHECKSUM_BYTES: usize = 4;
// Batch sequential file I/O to avoid a native filesystem/media check for
// each frame and checksum. The write buffer is reserved once per journal.
const IO_BUFFER_BYTES: usize = 4096;
const OLD_INDEX_BYTES: usize = 44;
const INDEX_BYTES: usize = 96;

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

// A fixed-depth directory tree keeps even FAT short-name lookup bounded by
// 256 entries per directory, independent of the total number of segments.
fn segment_path(directory: &Path, number: u32, legacy: u8) -> PathBuf {
    if number < 2 && legacy & (1 << number) != 0 {
        return directory.join(if number == 0 { "OLD.NXL" } else { "ACTIVE.NXL" });
    }
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut name = *b"SEGMENTS/00/00/00/00.NXL";
    for (position, byte) in [9, 12, 15, 18].into_iter().zip(number.to_be_bytes()) {
        name[position] = HEX[usize::from(byte >> 4)];
        name[position + 1] = HEX[usize::from(byte & 15)];
    }
    directory.join(std::str::from_utf8(&name).unwrap())
}

// NuttX FAT distinguishes a missing intermediate directory (ENOTDIR) from
// a missing leaf (ENOENT). Check the parent before treating ENOTDIR as absent.
fn metadata_if_exists(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotADirectory => {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                if metadata_if_exists(parent)?.is_none() {
                    return Ok(None);
                }
            }
            Err(error)
        }
        Err(error) => Err(error),
    }
}

fn ensure_directory(path: &Path) -> io::Result<()> {
    if let Some(metadata) = metadata_if_exists(path)? {
        return if metadata.is_dir() {
            Ok(())
        } else {
            Err(io::ErrorKind::NotADirectory.into())
        };
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        ensure_directory(parent)?;
    }
    fs::create_dir(path)
}

fn index_path(directory: &Path, generation: u64) -> PathBuf {
    directory.join(if generation & 1 == 0 {
        "INDEX0.BIN"
    } else {
        "INDEX1.BIN"
    })
}

/// Position in the retained persistent log history.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Cursor {
    segment: Option<u32>,
    next: u64,
    offset: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Receipt {
    destination: [u8; 32],
    cursor: Cursor,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Index {
    generation: u64,
    oldest: u32,
    active: u32,
    oldest_sequence: u64,
    active_sequence: u64,
    // Only the two files imported from the preceding format use legacy names.
    legacy: u8,
    receipt: Option<Receipt>,
}

impl Index {
    fn encode(self) -> [u8; INDEX_BYTES] {
        let mut bytes = [0; INDEX_BYTES];
        bytes[..4].copy_from_slice(b"NXJ2");
        bytes[4..12].copy_from_slice(&self.generation.to_le_bytes());
        bytes[12..16].copy_from_slice(&self.oldest.to_le_bytes());
        bytes[16..20].copy_from_slice(&self.active.to_le_bytes());
        bytes[20..28].copy_from_slice(&self.oldest_sequence.to_le_bytes());
        bytes[28..36].copy_from_slice(&self.active_sequence.to_le_bytes());
        bytes[36] = self.legacy;
        if let Some(receipt) = self.receipt {
            bytes[37] = 1;
            bytes[40..72].copy_from_slice(&receipt.destination);
            bytes[72..76].copy_from_slice(&receipt.cursor.segment.unwrap().to_le_bytes());
            bytes[76..84].copy_from_slice(&receipt.cursor.next.to_le_bytes());
            bytes[84..92].copy_from_slice(&receipt.cursor.offset.to_le_bytes());
        }
        let checksum = crc32(&bytes[..92]);
        bytes[92..].copy_from_slice(&checksum.to_le_bytes());
        bytes
    }

    fn decode(bytes: &[u8]) -> io::Result<Self> {
        let checksum_offset = match bytes.len() {
            OLD_INDEX_BYTES if &bytes[..4] == b"NXJ1" => 40,
            INDEX_BYTES if &bytes[..4] == b"NXJ2" => 92,
            _ => return Err(io::ErrorKind::InvalidData.into()),
        };
        if crc32(&bytes[..checksum_offset])
            != u32::from_le_bytes(bytes[checksum_offset..].try_into().unwrap())
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let receipt = match (bytes.len(), bytes[37]) {
            (OLD_INDEX_BYTES, _) | (_, 0) => None,
            (INDEX_BYTES, 1) => Some(Receipt {
                destination: bytes[40..72].try_into().unwrap(),
                cursor: Cursor {
                    segment: Some(u32::from_le_bytes(bytes[72..76].try_into().unwrap())),
                    next: u64::from_le_bytes(bytes[76..84].try_into().unwrap()),
                    offset: u64::from_le_bytes(bytes[84..92].try_into().unwrap()),
                },
            }),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        };
        let index = Self {
            generation: u64::from_le_bytes(bytes[4..12].try_into().unwrap()),
            oldest: u32::from_le_bytes(bytes[12..16].try_into().unwrap()),
            active: u32::from_le_bytes(bytes[16..20].try_into().unwrap()),
            oldest_sequence: u64::from_le_bytes(bytes[20..28].try_into().unwrap()),
            active_sequence: u64::from_le_bytes(bytes[28..36].try_into().unwrap()),
            legacy: bytes[36],
            receipt,
        };
        if index.oldest > index.active
            || index.oldest_sequence > index.active_sequence
            || (index.oldest == index.active && index.oldest_sequence != index.active_sequence)
            || index.legacy > 3
            || (index.active < 2 && index.legacy & (1 << index.active) != 0)
            || index.receipt.is_some_and(|receipt| {
                let segment = receipt.cursor.segment.unwrap();
                segment < index.oldest
                    || segment > index.active
                    || receipt.cursor.next < index.oldest_sequence
                    || receipt.cursor.offset > LEGACY_MAX_BYTES
            })
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(index)
    }

    fn load(directory: &Path) -> io::Result<Option<Self>> {
        let mut latest: Option<Self> = None;
        let mut found = 0;
        for slot in 0..2 {
            let mut file = match File::open(index_path(directory, slot)) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            found |= 1 << slot;
            let length = file.metadata()?.len();
            if length != INDEX_BYTES as u64 && length != OLD_INDEX_BYTES as u64 {
                continue;
            }
            let mut bytes = [0; INDEX_BYTES];
            let bytes = &mut bytes[..length as usize];
            file.read_exact(bytes)?;
            if let Ok(index) = Self::decode(bytes) {
                if index.generation & 1 == slot
                    && latest.is_none_or(|previous| index.generation > previous.generation)
                {
                    latest = Some(index);
                }
            }
        }
        // An interrupted initial write may leave only the first slot. The
        // initializer verifies that its proposed segment is the sole empty
        // path before replacing it. Two invalid copies require repair.
        if found > 1 && latest.is_none() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(latest)
    }

    fn write(self, directory: &Path) -> io::Result<()> {
        // Replace only the inactive copy. The other copy and all files it
        // names remain intact until this write has synchronized successfully.
        let mut file = File::create(index_path(directory, self.generation))?;
        file.write_all(&self.encode())?;
        file.sync_all()
    }
}

struct Segment {
    file: File,
    first: Option<u64>,
    len: u64,
    next: u64,
}

impl Segment {
    fn scan(
        path: &Path,
        limit: u64,
        active: bool,
        scratch: &mut [u8],
        cancelled: &impl Fn() -> bool,
    ) -> io::Result<Self> {
        let mut file = OpenOptions::new().read(true).write(active).open(path)?;
        if file.metadata()?.len() > limit {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut first = None;
        let mut len = 0;
        let mut next = 0;
        let mut torn_tail = false;
        {
            let mut reader = BufReader::with_capacity(IO_BUFFER_BYTES, &mut file);
            loop {
                if cancelled() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let frame = match read_checked(&mut reader, scratch) {
                    Ok(Some(frame)) => frame,
                    Ok(None) => break,
                    Err(error) if active && error.kind() == io::ErrorKind::UnexpectedEof => {
                        torn_tail = true;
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
                len += frame.len() as u64 + CHECKSUM_BYTES as u64;
            }
        }
        if torn_tail {
            file.set_len(len)?;
        }
        if active {
            // A same-boot restart may see complete writes from a failed
            // owner. Synchronize them before admitting the recovered prefix.
            file.sync_all()?;
        }
        Ok(Self {
            file,
            first,
            len,
            next,
        })
    }

    fn empty(path: &Path, next: u64) -> io::Result<Self> {
        ensure_directory(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        // An interrupted rotation can leave this empty file. Never overwrite
        // records belonging to an unknown or newer index.
        if file.metadata()?.len() != 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        file.sync_all()?;
        Ok(Self {
            file,
            first: None,
            len: 0,
            next,
        })
    }
}

// A pre-index journal is imported once, without rewriting the old records.
// Normal startup subsequently reads only the two index copies and active file.
fn import_legacy<const N: usize>(
    directory: &Path,
    cancelled: &impl Fn() -> bool,
) -> io::Result<Index> {
    let mut scratch = [0; N];
    let mut index = Index {
        generation: 0,
        oldest: 0,
        active: 0,
        oldest_sequence: 0,
        active_sequence: 0,
        legacy: 0,
        receipt: None,
    };
    for (number, name) in [(0, "OLD.NXL"), (1, "ACTIVE.NXL")] {
        let segment = match Segment::scan(
            &directory.join(name),
            LEGACY_MAX_BYTES,
            number == 1,
            &mut scratch,
            cancelled,
        ) {
            Ok(segment) => segment,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if let Some(first) = segment.first {
            if index.legacy == 0 {
                index.oldest = number;
                index.oldest_sequence = first;
            } else if first != index.active_sequence {
                return Err(io::ErrorKind::InvalidData.into());
            }
            index.legacy |= 1 << number;
            index.active = number + 1;
            index.active_sequence = segment.next;
        }
    }
    Ok(index)
}

// With no index, only the exact empty path of an interrupted first creation
// can be reused. Stop at the first unexpected entry; never enumerate an archive.
fn check_initial_path(directory: &Path, path: &Path) -> io::Result<()> {
    let root = directory.join("SEGMENTS");
    let mut parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut child = path;
    loop {
        match fs::read_dir(parent) {
            Ok(mut entries) => {
                if let Some(entry) = entries.next() {
                    if entry?.path() != child || entries.next().is_some() {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error)
                if error.kind() == io::ErrorKind::NotADirectory
                    && metadata_if_exists(parent)?.is_none() => {}
            Err(error) => return Err(error),
        }
        if parent == root {
            return Ok(());
        }
        child = parent;
        parent = parent.parent().ok_or(io::ErrorKind::InvalidInput)?;
    }
}

/// The active file and immutable numbered segments use the same NXL1 frame
/// format. Retire only the oldest segments when the filesystem needs space.
/// The active segment is the only data scanned on normal startup.
pub struct Journal<const N: usize> {
    directory: PathBuf,
    index: Index,
    receipt: Option<Receipt>,
    active: Segment,
    reader: Option<(u32, File, u64)>,
    pending: Vec<u8>,
    limit: u64,
    durable: u64,
    next: u64,
    rotated: u64,
    space_pending: bool,
    failed: bool,
}

impl<const N: usize> Journal<N> {
    /// Open or recover the journal at the supplied directory and storage limit.
    pub fn open(directory: &Path, limit: u64) -> io::Result<Self> {
        Self::open_for(directory, limit, || false)
    }

    pub(super) fn open_for(
        directory: &Path,
        limit: u64,
        cancelled: impl Fn() -> bool,
    ) -> io::Result<Self> {
        if N < super::HEADER
            || !(N as u64 + CHECKSUM_BYTES as u64..=MAX_SEGMENT_BYTES).contains(&limit)
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        ensure_directory(directory)?;
        let (index, active) = match Index::load(directory)? {
            Some(index) => {
                if let Some(successor) = index.active.checked_add(1) {
                    match metadata_if_exists(&segment_path(directory, successor, index.legacy))? {
                        Some(metadata) if metadata.len() != 0 => {
                            // A newer index may have been damaged after its
                            // successor received records. Never append using
                            // the older sequence range in this case.
                            return Err(io::ErrorKind::InvalidData.into());
                        }
                        _ => {}
                    }
                }
                let path = segment_path(directory, index.active, index.legacy);
                let mut scratch = [0; N];
                let mut active =
                    Segment::scan(&path, MAX_SEGMENT_BYTES, true, &mut scratch, &cancelled)?;
                if active
                    .first
                    .is_some_and(|first| first != index.active_sequence)
                {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                if active.first.is_none() {
                    active.next = index.active_sequence;
                }
                if index.oldest != index.active {
                    // Detect a missing retained file before recording new data.
                    fs::metadata(segment_path(directory, index.oldest, index.legacy))?;
                }
                (index, active)
            }
            None => {
                let index = import_legacy::<N>(directory, &cancelled)?;
                let path = segment_path(directory, index.active, index.legacy);
                check_initial_path(directory, &path)?;
                let active = Segment::empty(&path, index.active_sequence)?;
                index.write(directory)?;
                (index, active)
            }
        };
        if index.receipt.is_some_and(|receipt| {
            receipt.cursor.next > active.next
                || (receipt.cursor.segment == Some(index.active)
                    && receipt.cursor.offset > active.len)
        }) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut journal = Self {
            directory: directory.to_owned(),
            index,
            receipt: index.receipt,
            durable: active.len,
            next: active.next,
            // Resolve cold FAT free-cluster hints before the recorder enables
            // capture, even if reopening a partially filled segment.
            space_pending: true,
            active,
            reader: None,
            pending: Vec::with_capacity(IO_BUFFER_BYTES),
            limit,
            rotated: 0,
            failed: false,
        };
        // An index is advanced before unlinking its oldest file. Complete at
        // most that one pending deletion after an interrupted retirement.
        if index.oldest > 0 {
            journal.remove_segment(index.oldest - 1)?;
        }
        Ok(journal)
    }

    /// Return the sequence expected for the next appended log frame.
    pub fn next_sequence(&self) -> u64 {
        self.next
    }
    /// Records retired by capacity-based rotation, including unuploaded records.
    pub fn rotated_records(&self) -> u64 {
        self.rotated
    }
    /// Whether the journal contains writes not yet committed.
    pub fn uncommitted(&self) -> bool {
        self.active.len != self.durable
    }

    fn flush_pending(&mut self) -> io::Result<()> {
        if !self.pending.is_empty() {
            let offset = self.active.len - self.pending.len() as u64;
            self.active.file.seek(SeekFrom::Start(offset))?;
            self.active.file.write_all(&self.pending)?;
            self.pending.clear();
        }
        Ok(())
    }

    /// Make pending journal data durable and update the committed state.
    pub fn commit(&mut self) -> io::Result<()> {
        if self.failed {
            return Err(io::ErrorKind::Other.into());
        }
        if self.uncommitted() {
            if let Err(error) = self
                .flush_pending()
                .and_then(|_| self.active.file.sync_all())
            {
                self.failed = true;
                return Err(error);
            }
            self.durable = self.active.len;
        }
        Ok(())
    }

    fn publish_index(&mut self, mut index: Index) -> io::Result<()> {
        // Space reclamation may overtake a batch still in flight.
        if self
            .receipt
            .is_some_and(|receipt| receipt.cursor.segment.unwrap() < index.oldest)
        {
            self.receipt = None;
        }
        index.receipt = self.receipt;
        index.generation = self
            .index
            .generation
            .checked_add(1)
            .ok_or(io::ErrorKind::InvalidData)?;
        index.write(&self.directory)?;
        self.index = index;
        Ok(())
    }

    pub(super) fn replay_cursor(&self, destination: [u8; 32]) -> Cursor {
        self.receipt
            .filter(|receipt| receipt.destination == destination)
            .map_or_else(Cursor::default, |receipt| receipt.cursor)
    }

    /// Record a durable receipt returned by the transport owner. Checkpoint
    /// across segment boundaries and on clean shutdown, avoiding a metadata
    /// write for every network batch. An abrupt reset may repeat one segment.
    pub(super) fn acknowledge(&mut self, destination: [u8; 32], cursor: Cursor) -> io::Result<()> {
        let Some(segment) = cursor.segment else {
            return Ok(());
        };
        if segment < self.index.oldest {
            return Ok(());
        }
        let receipt = Receipt {
            destination,
            cursor,
        };
        if self.receipt.is_some_and(|previous| {
            previous.destination == destination && previous.cursor.next >= cursor.next
        }) {
            return Ok(());
        }
        self.receipt = Some(receipt);
        if self.index.receipt.is_none_or(|previous| {
            previous.destination != destination || previous.cursor.segment != cursor.segment
        }) {
            self.checkpoint_receipt()?;
        }
        Ok(())
    }

    pub(super) fn checkpoint_receipt(&mut self) -> io::Result<()> {
        if self.receipt != self.index.receipt {
            self.publish_index(self.index)?;
        }
        Ok(())
    }

    fn remove_segment(&mut self, number: u32) -> io::Result<()> {
        if self.reader.as_ref().is_some_and(|(id, _, _)| *id == number) {
            self.reader = None;
        }
        let path = segment_path(&self.directory, number, self.index.legacy);
        if metadata_if_exists(&path)?.is_none() {
            return Ok(());
        }
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        }
        // Drop empty directory buckets as the oldest segment crosses them.
        // Keep the journal directory itself, which also owns the index copies.
        let mut parent = path.parent();
        while let Some(dir) = parent.filter(|dir| *dir != self.directory) {
            match fs::remove_dir(dir) {
                Ok(()) => parent = dir.parent(),
                Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => break,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn retire_oldest(&mut self) -> io::Result<()> {
        let old = self.index.oldest;
        if old == self.index.active {
            return Err(io::ErrorKind::StorageFull.into());
        }
        let mut index = self.index;
        index.oldest += 1;
        index.oldest_sequence = if index.oldest == index.active {
            index.active_sequence
        } else {
            let mut file = File::open(segment_path(&self.directory, index.oldest, index.legacy))?;
            let mut scratch = [0; N];
            let bytes = read_checked(&mut file, &mut scratch)?.ok_or(io::ErrorKind::InvalidData)?;
            decode(bytes)?.sequence
        };
        let retired = index
            .oldest_sequence
            .checked_sub(self.index.oldest_sequence)
            .filter(|n| *n > 0)
            .ok_or(io::ErrorKind::InvalidData)?;
        self.publish_index(index)?;
        self.remove_segment(old)?;
        self.rotated = self.rotated.saturating_add(retired);
        Ok(())
    }

    fn ensure_space(
        &mut self,
        space: &impl Fn(&Path) -> io::Result<Space>,
        cancelled: &impl Fn() -> bool,
    ) -> io::Result<()> {
        loop {
            if cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let info = space(&self.directory)?;
            // Reserve filesystem metadata and room for other card users. The
            // reserve grows with the volume, capped at 64 MiB.
            let reserve = (info.total / 100).clamp(64 * 1024, 64 * 1024 * 1024);
            let required = self
                .limit
                .saturating_sub(self.active.len)
                .saturating_add(reserve);
            if info.total < required {
                return Err(io::ErrorKind::StorageFull.into());
            }
            if info.available >= required {
                self.space_pending = false;
                return Ok(());
            }
            self.retire_oldest()?;
        }
    }

    fn rotate(&mut self) -> io::Result<()> {
        self.commit()?;
        let mut index = self.index;
        index.active = index
            .active
            .checked_add(1)
            .ok_or(io::ErrorKind::StorageFull)?;
        index.active_sequence = self.next;
        let path = segment_path(&self.directory, index.active, index.legacy);
        let active = Segment::empty(&path, self.next)?;
        // Publish before admitting any new records. Until this succeeds the
        // old active is still valid and the new file is empty.
        self.publish_index(index)?;
        self.active = active;
        self.durable = 0;
        self.space_pending = true;
        Ok(())
    }

    /// Reserve a full frame before asking a source to encode; repeat decoding
    /// metadata whenever a new segment is opened.
    pub(super) fn prepare_frame(&mut self, cancelled: impl Fn() -> bool) -> io::Result<bool> {
        if self.failed {
            return Err(io::ErrorKind::Other.into());
        }
        let rotated = self.active.len + N as u64 + CHECKSUM_BYTES as u64 > self.limit;
        let result = (|| {
            if rotated {
                self.rotate()?;
            }
            if self.space_pending {
                self.ensure_space(&storage::space, &cancelled)?;
            }
            Ok(rotated)
        })();
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    /// Append one complete encoded log frame to the bounded journal.
    pub fn append(&mut self, frame: &[u8]) -> io::Result<()> {
        if self.failed {
            return Err(io::ErrorKind::Other.into());
        }
        if frame.len() > N || decode(frame)?.sequence != self.next {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let next = self.next.checked_add(1).ok_or(io::ErrorKind::InvalidData)?;
        let bytes = frame.len() as u64 + CHECKSUM_BYTES as u64;
        let result = (|| {
            if self.active.len + bytes > self.limit {
                self.rotate()?;
            }
            if self.space_pending {
                self.ensure_space(&storage::space, &|| false)?;
            }
            let checksum = crc32(frame).to_le_bytes();
            if self.pending.len() + bytes as usize > IO_BUFFER_BYTES {
                self.flush_pending()?;
            }
            if bytes as usize <= IO_BUFFER_BYTES {
                self.pending.extend_from_slice(frame);
                self.pending.extend_from_slice(&checksum);
            } else {
                self.active.file.seek(SeekFrom::Start(self.active.len))?;
                self.active.file.write_all(frame)?;
                self.active.file.write_all(&checksum)?;
            }
            self.active.first.get_or_insert(self.next);
            self.active.len += bytes;
            self.active.next = next;
            self.next = next;
            Ok(())
        })();
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    fn read_file(&mut self, number: u32) -> io::Result<(&mut File, u64)> {
        if number == self.index.active {
            // The active handle is shared with writes to avoid stale FAT sector caches.
            return Ok((&mut self.active.file, self.durable));
        }
        if self.reader.as_ref().is_none_or(|(id, _, _)| *id != number) {
            let file = File::open(segment_path(&self.directory, number, self.index.legacy))?;
            let len = file.metadata()?.len();
            let limit = if number < 2 && self.index.legacy & (1 << number) != 0 {
                LEGACY_MAX_BYTES
            } else {
                MAX_SEGMENT_BYTES
            };
            if len == 0 || len > limit {
                return Err(io::ErrorKind::InvalidData.into());
            }
            self.reader = Some((number, file, len));
        }
        let (_, file, len) = self.reader.as_mut().unwrap();
        Ok((file, *len))
    }

    // Resolve the next durable byte without scanning older segments. A
    // cursor that falls behind retention starts at the oldest record.
    fn read_position(&mut self, cursor: &mut Cursor) -> io::Result<Option<(u32, u64)>> {
        if self.failed {
            return Err(io::ErrorKind::Other.into());
        }
        if cursor.segment.is_none_or(|id| id < self.index.oldest) {
            *cursor = Cursor {
                segment: Some(self.index.oldest),
                next: self.index.oldest_sequence,
                offset: 0,
            };
        }
        loop {
            let number = cursor.segment.unwrap();
            let active = self.index.active;
            if number > active {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if number == active && cursor.offset == 0 && cursor.next != self.index.active_sequence {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let (_, end) = self.read_file(number)?;
            if cursor.offset > end {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if cursor.offset < end {
                return Ok(Some((number, end)));
            }
            if number == active {
                return Ok(None);
            }
            cursor.segment = Some(number + 1);
            cursor.offset = 0;
        }
    }

    /// Read one synchronized record. A cursor that falls behind retention
    /// jumps to the oldest sequence; any other discontinuity is an error.
    pub fn read(
        &mut self,
        cursor: &mut Cursor,
        scratch: &mut [u8; N],
    ) -> io::Result<Option<Frame<N>>> {
        let Some((number, end)) = self.read_position(cursor)? else {
            return Ok(None);
        };
        let (file, _) = self.read_file(number)?;
        file.seek(SeekFrom::Start(cursor.offset))?;
        let bytes = read_checked(&mut file.take(end - cursor.offset), scratch)?
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        let sequence = decode(bytes)?.sequence;
        if sequence != cursor.next {
            return Err(io::ErrorKind::InvalidData.into());
        }
        cursor.offset += bytes.len() as u64 + CHECKSUM_BYTES as u64;
        cursor.next = sequence.checked_add(1).ok_or(io::ErrorKind::InvalidData)?;
        Ok(Some(Frame::from_bytes(bytes)?))
    }

    /// Read one bounded chunk directly into the transferable upload buffer.
    /// Verify and remove the on-disk CRCs in place. The compacted frames
    /// start four bytes into the buffer, using the first record's CRC space
    /// to fit a maximum-sized frame. An incomplete final record remains at
    /// the cursor for the next call.
    pub(super) fn read_batch(
        &mut self,
        cursor: &mut Cursor,
        output: &mut [u8],
    ) -> io::Result<Option<(usize, u64)>> {
        let Some((number, end)) = self.read_position(cursor)? else {
            return Ok(None);
        };
        let count = (end - cursor.offset).min(output.len() as u64) as usize;
        let (file, _) = self.read_file(number)?;
        file.seek(SeekFrom::Start(cursor.offset))?;
        file.read_exact(&mut output[..count])?;
        let mut input = 0;
        let mut written = 0;
        while input + HEADER <= count {
            let length = frame_length(&output[input..input + HEADER])?;
            if length > N {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let frame_end = input + length;
            let record_end = frame_end + CHECKSUM_BYTES;
            if record_end > count {
                break;
            }
            let frame = &output[input..frame_end];
            let checksum = u32::from_le_bytes(output[frame_end..record_end].try_into().unwrap());
            if crc32(frame) != checksum || decode(frame)?.sequence != cursor.next {
                return Err(io::ErrorKind::InvalidData.into());
            }
            // The first move may overlap its own checked CRC. Subsequent
            // moves are at or before their source and leave unread bytes intact.
            output.copy_within(input..frame_end, CHECKSUM_BYTES + written);
            input = record_end;
            written += length;
            cursor.offset += length as u64 + CHECKSUM_BYTES as u64;
            cursor.next = cursor
                .next
                .checked_add(1)
                .ok_or(io::ErrorKind::InvalidData)?;
        }
        if written == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(Some((written, cursor.next - 1)))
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
    use crate::logs::Kind;
    use std::cell::Cell;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn path() -> PathBuf {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        std::env::temp_dir().join(format!(
            "nxrs-journal-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn frame(sequence: u64) -> Frame<128> {
        Frame::build(Kind::Syslog, sequence, "", |out| {
            out[..8].copy_from_slice(&sequence.to_le_bytes());
            Ok(Some(8))
        })
        .unwrap()
        .unwrap()
    }

    fn append(journal: &mut Journal<128>, end: u64) {
        for sequence in journal.next_sequence()..end {
            journal.append(frame(sequence).as_ref()).unwrap();
        }
        journal.commit().unwrap();
    }

    fn check_read(journal: &mut Journal<128>, cursor: &mut Cursor, start: u64, end: u64) {
        let mut scratch = [0; 128];
        for sequence in start..end {
            let value = journal.read(cursor, &mut scratch).unwrap().unwrap();
            assert_eq!(decode(value.as_ref()).unwrap().sequence, sequence);
        }
        assert!(journal.read(cursor, &mut scratch).unwrap().is_none());
    }

    #[test]
    fn many_segments_recover_only_the_active_file_and_replay_all_records() {
        assert_eq!(crc32(b"123456789"), 0xcbf43926);
        let path = path();
        let mut journal = Journal::<128>::open(&path, 136).unwrap();
        journal.append(frame(0).as_ref()).unwrap();
        assert!(journal
            .read(&mut Cursor::default(), &mut [0; 128])
            .unwrap()
            .is_none());
        append(&mut journal, 81);
        assert_eq!(journal.index.active, 20);
        assert_eq!(journal.rotated_records(), 0);
        let active = segment_path(&path, journal.index.active, 0);
        let length = fs::metadata(&active).unwrap().len();
        drop(journal);
        OpenOptions::new()
            .append(true)
            .open(&active)
            .unwrap()
            .write_all(b"NXL")
            .unwrap();
        let scans = Cell::new(0);
        let mut journal = Journal::<128>::open_for(&path, 136, || {
            scans.set(scans.get() + 1);
            false
        })
        .unwrap();
        assert_eq!(
            scans.get(),
            2,
            "recovery examines only one active record and the partial tail"
        );
        assert_eq!(journal.next_sequence(), 81);
        assert_eq!(fs::metadata(&active).unwrap().len(), length);
        check_read(&mut journal, &mut Cursor::default(), 0, 81);
        drop(journal);
        let mut damaged = OpenOptions::new().write(true).open(&active).unwrap();
        damaged.seek(SeekFrom::Start(16)).unwrap();
        damaged.write_all(&[0xff]).unwrap();
        drop(damaged);
        assert_eq!(
            Journal::<128>::open(&path, 136).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn batched_replay_preserves_crc_boundaries_and_durable_prefix() {
        let path = path();
        let mut journal = Journal::<128>::open(&path, 136).unwrap();
        append(&mut journal, 10);
        journal.append(frame(10).as_ref()).unwrap();
        let mut cursor = Cursor::default();
        // Two 28-byte disk records fit, but the partial third must be left
        // for the next read. Also cross sealed-to-active boundaries.
        let mut batch = [0; 64];
        let mut expected = 0;
        while let Some((len, last)) = journal.read_batch(&mut cursor, &mut batch).unwrap() {
            let (records, remainder) =
                batch[CHECKSUM_BYTES..CHECKSUM_BYTES + len].as_chunks::<24>();
            assert!(remainder.is_empty());
            for bytes in records {
                assert_eq!(bytes, frame(expected).as_ref());
                expected += 1;
            }
            assert_eq!(last, expected - 1);
        }
        assert_eq!(expected, 10);
        journal.commit().unwrap();
        // A frame and its CRC fit exactly in the prefixed buffer.
        let mut exact = [0; 28];
        assert_eq!(
            journal.read_batch(&mut cursor, &mut exact).unwrap(),
            Some((24, 10))
        );
        assert_eq!(&exact[CHECKSUM_BYTES..], frame(10).as_ref());
        drop(journal);
        let first = segment_path(&path, 0, 0);
        let mut damaged = OpenOptions::new().write(true).open(first).unwrap();
        damaged.seek(SeekFrom::Start(24)).unwrap();
        damaged.write_all(&[0]).unwrap();
        drop(damaged);
        let mut journal = Journal::<128>::open(&path, 136).unwrap();
        assert_eq!(
            journal
                .read_batch(&mut Cursor::default(), &mut batch)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        drop(journal);
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn upload_receipt_resumes_for_the_same_destination() {
        let path = path();
        let mut journal = Journal::<128>::open(&path, 136).unwrap();
        append(&mut journal, 16);
        let mut cursor = Cursor::default();
        let mut scratch = [0; 128];
        for _ in 0..9 {
            journal.read(&mut cursor, &mut scratch).unwrap().unwrap();
        }
        journal.acknowledge([1; 32], cursor).unwrap();
        for _ in 0..2 {
            journal.read(&mut cursor, &mut scratch).unwrap().unwrap();
        }
        journal.acknowledge([1; 32], cursor).unwrap();
        journal.checkpoint_receipt().unwrap();
        drop(journal);
        let mut journal = Journal::<128>::open(&path, 136).unwrap();
        let mut same = journal.replay_cursor([1; 32]);
        check_read(&mut journal, &mut same, 11, 16);
        let mut replacement = journal.replay_cursor([2; 32]);
        check_read(&mut journal, &mut replacement, 0, 16);
        drop(journal);
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn retention_uses_available_space_and_resumes_interrupted_retirement() {
        let path = path();
        let mut journal = Journal::<128>::open(&path, 136).unwrap();
        append(&mut journal, 16);
        let mut cursor = Cursor::default();
        let mut scratch = [0; 128];
        journal.read(&mut cursor, &mut scratch).unwrap().unwrap();
        let oldest = segment_path(&path, 0, 0);
        let second = segment_path(&path, 1, 0);
        // Capacity stays insufficient until the two oldest segments are retired.
        journal
            .ensure_space(
                &|_| {
                    Ok(Space {
                        total: 1024 * 1024,
                        available: if second.exists() {
                            64 * 1024
                        } else {
                            128 * 1024
                        },
                    })
                },
                &|| false,
            )
            .unwrap();
        assert!(!oldest.exists() && !second.exists());
        assert_eq!(journal.rotated_records(), 8);
        check_read(&mut journal, &mut cursor, 8, 16);
        let third = segment_path(&path, 2, 0);
        let mut index = journal.index;
        index.oldest = 3;
        index.oldest_sequence = 12;
        journal.publish_index(index).unwrap();
        drop(journal); // Power loss before unlinking the retired file.
        assert!(third.exists());
        let mut journal = Journal::<128>::open(&path, 136).unwrap();
        assert!(!third.exists());
        check_read(&mut journal, &mut Cursor::default(), 12, 16);
        assert_eq!(
            journal
                .ensure_space(
                    &|_| Ok(Space {
                        total: 1024 * 1024,
                        available: 0
                    }),
                    &|| false
                )
                .unwrap_err()
                .kind(),
            io::ErrorKind::StorageFull
        );
        assert_eq!(journal.index.oldest, 3);
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn a_torn_index_retains_previous_generation_and_an_empty_successor() {
        let path = path();
        Segment::empty(&segment_path(&path, 0, 0), 0).unwrap();
        fs::write(index_path(&path, 0), b"NXJ").unwrap();
        let mut journal = Journal::<128>::open(&path, 136).unwrap();
        append(&mut journal, 4);
        let successor = segment_path(&path, 1, 0);
        Segment::empty(&successor, 4).unwrap();
        fs::write(index_path(&path, 1), b"NXJ").unwrap();
        drop(journal);
        let mut journal = Journal::<128>::open(&path, 136).unwrap();
        append(&mut journal, 5);
        assert_eq!(journal.index.active, 1);
        check_read(&mut journal, &mut Cursor::default(), 0, 5);
        drop(journal);
        fs::write(index_path(&path, 1), b"broken").unwrap();
        // The successor contains admitted records, so falling back to the
        // older index here would reuse a sequence. Retain both files.
        assert_eq!(
            Journal::<128>::open(&path, 136).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
        fs::write(index_path(&path, 0), b"broken").unwrap();
        fs::write(index_path(&path, 1), b"broken").unwrap();
        assert_eq!(
            Journal::<128>::open(&path, 136).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn legacy_records_survive_import_and_corruption_is_detected_during_replay() {
        let path = path();
        fs::create_dir(&path).unwrap();
        for (name, range) in [("OLD.NXL", 10..14), ("ACTIVE.NXL", 14..22)] {
            let mut file = File::create(path.join(name)).unwrap();
            for sequence in range {
                let record = frame(sequence);
                file.write_all(record.as_ref()).unwrap();
                file.write_all(&crc32(record.as_ref()).to_le_bytes())
                    .unwrap();
            }
            file.sync_all().unwrap();
        }
        let mut journal = Journal::<128>::open(&path, 136).unwrap();
        assert_eq!(journal.next_sequence(), 22);
        append(&mut journal, 25);
        check_read(&mut journal, &mut Cursor::default(), 10, 25);
        drop(journal);
        let mut file = OpenOptions::new()
            .write(true)
            .open(path.join("OLD.NXL"))
            .unwrap();
        file.seek(SeekFrom::Start(16)).unwrap();
        file.write_all(&[0xff]).unwrap();
        drop(file);
        // Recovery does not open or scan sealed files, whose CRC is checked
        // when replay reaches them.
        let mut journal = Journal::<128>::open(&path, 136).unwrap();
        assert_eq!(journal.next_sequence(), 25);
        assert_eq!(
            journal
                .read(&mut Cursor::default(), &mut [0; 128])
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::InvalidData
        );
        fs::remove_dir_all(path).unwrap();
    }
}
