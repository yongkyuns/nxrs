//! Public history contract against file-backed NOR and exhaustive prefix cuts.
use flash::{Error as FlashError, Geometry, Partition};
use recording::{Cursor, Error, Gap, History, RecordMeta, Retention, WritePhase};
use std::fs::{self, File, OpenOptions};
use std::io::{Cursor as Memory, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

const ID: u64 = 0x0102030405060708;
const HEADER: usize = 68;
const FOOTER: usize = 36;
const SMALL: Geometry = Geometry {
    capacity: 3 * 512,
    program_size: 32,
    erase_size: 512,
};
const REALISTIC: Geometry = Geometry {
    capacity: 3 * 4096,
    program_size: 256,
    erase_size: 4096,
};
const GOLDEN_PAYLOAD: [u8; 6] = [0, 0xff, 0x55, 0xaa, 0x12, 0x34];

fn cursor(record_id: u64) -> Cursor {
    Cursor {
        history_id: ID,
        record_id,
    }
}

fn meta(sequence: u64) -> RecordMeta {
    RecordMeta {
        stream_id: 0x1020304050607080,
        first_sample: sequence * 320,
        sample_count: 320,
        missing_before: if sequence > 0 {
            Gap::Known(320)
        } else {
            Gap::None
        },
        timestamp_us: 123456789,
        payload_format: 0x1234,
        payload_version: 1,
    }
}

fn payload(id: u8) -> [u8; 91] {
    [id; 91]
}

trait Media: Read + Write + Seek {
    fn persist(&mut self) -> std::io::Result<()>;
}

impl Media for Memory<Vec<u8>> {
    fn persist(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Media for File {
    fn persist(&mut self) -> std::io::Result<()> {
        self.sync_data()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    Erase,
    Program,
}

#[derive(Clone, Copy, Debug)]
struct Cut {
    operation: usize,
    bytes: usize,
}

/// Models aligned whole-block NOR programming, never changes zeroes back to
/// ones except for erase. A simulated cut applies only a prefix of one
/// mutation and reports an I/O error, including the case where all requested
/// bytes were applied before the error.
struct Nor<M> {
    media: M,
    geometry: Geometry,
    cut: Option<Cut>,
    trace: Vec<(Operation, usize)>,
    read_failure_after: Option<usize>,
}

impl Nor<Memory<Vec<u8>>> {
    fn memory(geometry: Geometry) -> Self {
        Self::new(
            Memory::new(vec![0xff; geometry.capacity as usize]),
            geometry,
        )
    }

    fn snapshot(self) -> Vec<u8> {
        self.media.into_inner()
    }

    fn restore(snapshot: &[u8], geometry: Geometry) -> Self {
        Self::new(Memory::new(snapshot.to_vec()), geometry)
    }
}

impl<M: Media> Nor<M> {
    fn new(media: M, geometry: Geometry) -> Self {
        Self {
            media,
            geometry,
            cut: None,
            trace: Vec::new(),
            read_failure_after: None,
        }
    }

    fn update(&mut self, operation: Operation, offset: u32, data: &[u8]) -> Result<(), FlashError> {
        let index = self.trace.len();
        self.trace.push((operation, data.len()));
        let cut = self.cut.filter(|cut| cut.operation == index);
        let bytes = cut.map_or(data.len(), |cut| cut.bytes);
        assert!(bytes <= data.len());
        self.media
            .seek(SeekFrom::Start(u64::from(offset)))
            .map_err(|_| FlashError::Io)?;
        self.media
            .write_all(&data[..bytes])
            .map_err(|_| FlashError::Io)?;
        self.media.persist().map_err(|_| FlashError::Io)?;
        if cut.is_some() {
            Err(FlashError::Io)
        } else {
            Ok(())
        }
    }

    fn check_range(&self, offset: u32, len: usize, alignment: u32) -> Result<(), FlashError> {
        if u64::from(offset) + len as u64 > u64::from(self.geometry.capacity) {
            return Err(FlashError::OutOfBounds);
        }
        if !offset.is_multiple_of(alignment) || !len.is_multiple_of(alignment as usize) {
            return Err(FlashError::Unaligned);
        }
        Ok(())
    }
}

impl<M: Media> Partition for Nor<M> {
    fn geometry(&self) -> Geometry {
        self.geometry
    }

    fn read(&mut self, offset: u32, output: &mut [u8]) -> Result<(), FlashError> {
        self.check_range(offset, output.len(), 1)?;
        if let Some(remaining) = &mut self.read_failure_after {
            if *remaining == 0 {
                return Err(FlashError::Io);
            }
            *remaining -= 1;
        }
        self.media
            .seek(SeekFrom::Start(u64::from(offset)))
            .map_err(|_| FlashError::Io)?;
        self.media.read_exact(output).map_err(|_| FlashError::Io)
    }

    fn program(&mut self, offset: u32, data: &[u8]) -> Result<(), FlashError> {
        self.check_range(offset, data.len(), self.geometry.program_size)?;
        let mut before = vec![0; data.len()];
        self.read(offset, &mut before)?;
        assert!(
            before.iter().zip(data).all(|(a, b)| a & b == *b),
            "program attempted a zero-to-one transition"
        );
        self.update(Operation::Program, offset, data)
    }

    fn erase(&mut self, offset: u32, length: u32) -> Result<(), FlashError> {
        self.check_range(offset, length as usize, self.geometry.erase_size)?;
        self.update(Operation::Erase, offset, &vec![0xff; length as usize])
    }
}

fn assert_record<P: Partition>(
    history: &mut History<P>,
    id: u64,
    expected: &[u8],
    metadata: RecordMeta,
) {
    let mut bytes = vec![0; expected.len()];
    let record = history.read(cursor(id), &mut bytes).unwrap();
    assert_eq!(record.cursor, cursor(id));
    assert_eq!(record.meta, metadata);
    assert_eq!(record.len, expected.len());
    assert_eq!(bytes, expected);
}

struct TemporaryFile(PathBuf);

impl TemporaryFile {
    fn new() -> (Self, File) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "nxrs-history-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        (Self(path), file)
    }
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[test]
fn file_backed_4k_nor_matches_independent_version_1_bytes_and_reopens() {
    // Reference header/footer generated with Python struct and zlib.crc32.
    const EXPECTED_HEADER: [u8; HEADER] = [
        0x4e, 0x58, 0x52, 0x53, 0x52, 0x45, 0x43, 0x31, 0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02,
        0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80, 0x70, 0x60, 0x50, 0x40, 0x30,
        0x20, 0x10, 0x80, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x15, 0xcd, 0x5b, 0x07, 0x00,
        0x00, 0x00, 0x00, 0x40, 0x01, 0x00, 0x00, 0x40, 0x01, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00,
        0x34, 0x12, 0x01, 0x00, 0x8f, 0xd4, 0x5e, 0x66,
    ];
    const EXPECTED_FOOTER: [u8; FOOTER] = [
        0x4e, 0x58, 0x52, 0x43, 0x4d, 0x49, 0x54, 0x31, 0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02,
        0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x8f, 0xd4, 0x5e, 0x66, 0x6f, 0xc5,
        0xda, 0x0a, 0xd5, 0xfd, 0x0c, 0xf3,
    ];
    let (path, mut file) = TemporaryFile::new();
    file.write_all(&vec![0xff; REALISTIC.capacity as usize])
        .unwrap();
    file.sync_all().unwrap();
    let mut history = History::open(Nor::new(file, REALISTIC), ID, Retention::Preserve).unwrap();
    assert_eq!(history.max_payload_bytes(), 3772);
    assert_eq!(history.min_scratch_bytes(), 256);
    assert_eq!(history.range().unwrap().first, cursor(1));
    assert_eq!(history.range().unwrap().next, cursor(1));
    assert_eq!(
        history.read(cursor(1), &mut [0; 6]),
        Err(Error::NotCommitted)
    );
    assert_eq!(
        history
            .commit(meta(2), &GOLDEN_PAYLOAD, &mut [0; 256])
            .unwrap(),
        cursor(1)
    );
    let nor = history.into_partition();
    assert_eq!(
        nor.trace,
        [(Operation::Program, 256), (Operation::Program, 256)]
    );
    drop(nor);
    let image = fs::read(&path.0).unwrap();
    assert_eq!(image[..HEADER], EXPECTED_HEADER);
    assert_eq!(image[HEADER..HEADER + GOLDEN_PAYLOAD.len()], GOLDEN_PAYLOAD);
    assert!(image[HEADER + GOLDEN_PAYLOAD.len()..3840]
        .iter()
        .all(|byte| *byte == 0xff));
    assert_eq!(image[3840..3840 + FOOTER], EXPECTED_FOOTER);
    assert!(image[3840 + FOOTER..].iter().all(|byte| *byte == 0xff));

    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path.0)
        .unwrap();
    let mut history = History::open(Nor::new(file, REALISTIC), ID, Retention::Preserve).unwrap();
    assert_eq!(history.range().unwrap().next, cursor(2));
    assert_record(&mut history, 1, &GOLDEN_PAYLOAD, meta(2));
    assert_eq!(
        history.read(cursor(1), &mut [0; 5]),
        Err(Error::BufferTooSmall { required: 6 })
    );
    let mut unknown = meta(3);
    unknown.missing_before = Gap::Unknown;
    assert_eq!(
        history.commit(unknown, &[2; 3772], &mut [0; 512]).unwrap(),
        cursor(2)
    );
    assert_record(&mut history, 2, &[2; 3772], unknown);
}

#[test]
fn partially_programmed_unused_sector_requires_erase() {
    let mut dirty = Nor::memory(SMALL).snapshot();
    dirty[300] = 0; // Header and footer are blank, unused body is not.
    let mut history = History::open(Nor::restore(&dirty, SMALL), ID, Retention::Preserve).unwrap();
    history.commit(meta(1), &payload(1), &mut [0; 64]).unwrap();
    assert_record(&mut history, 1, &payload(1), meta(1));
    let nor = history.into_partition();
    assert_eq!(nor.trace[0], (Operation::Erase, 512));
    assert_eq!(nor.snapshot()[300], 0xff);

    let mut nor = Nor::restore(&dirty, SMALL);
    nor.cut = Some(Cut {
        operation: 0,
        bytes: 128,
    });
    let mut history = History::open(nor, ID, Retention::Preserve).unwrap();
    assert_eq!(
        history.commit(meta(1), &payload(1), &mut [0; 64]),
        Err(Error::WriteFailed {
            phase: WritePhase::Erase,
            cause: FlashError::Io
        })
    );
    let mut history = History::open(
        Nor::restore(&history.into_partition().snapshot(), SMALL),
        ID,
        Retention::Preserve,
    )
    .unwrap();
    assert_eq!(history.range().unwrap().next, cursor(1));
    history.commit(meta(1), &payload(1), &mut [0; 64]).unwrap();
    assert_record(&mut history, 1, &payload(1), meta(1));

    // A failed blank check must not erase or program anything.
    let mut nor = Nor::memory(SMALL);
    nor.read_failure_after = Some(6); // Three sectors, two metadata reads each.
    let mut history = History::open(nor, ID, Retention::Preserve).unwrap();
    assert_eq!(
        history.commit(meta(1), &payload(1), &mut [0; 64]),
        Err(Error::Flash(FlashError::Io))
    );
    assert_eq!(history.range(), Err(Error::NeedsReopen));
    let nor = history.into_partition();
    assert!(nor.trace.is_empty());
    assert!(nor.snapshot().iter().all(|byte| *byte == 0xff));
}

#[test]
fn input_and_preserve_quota_reject_before_io_and_stale_cursors_expire() {
    let mut nor = Nor::memory(SMALL);
    nor.read_failure_after = Some(0);
    assert!(matches!(
        History::open(nor, ID, Retention::Preserve),
        Err(Error::Flash(FlashError::Io))
    ));
    assert!(matches!(
        History::open(
            Nor::memory(Geometry {
                erase_size: 0,
                ..SMALL
            }),
            ID,
            Retention::Preserve
        ),
        Err(Error::InvalidGeometry)
    ));
    let mut history = History::open(Nor::memory(SMALL), ID, Retention::Preserve).unwrap();
    assert_eq!(history.remaining_records(), Ok(Some(3)));
    let mut invalid = meta(1);
    invalid.sample_count = 0;
    assert_eq!(
        history.commit(invalid, &payload(1), &mut [0; 64]),
        Err(Error::InvalidRecord)
    );
    assert_eq!(
        history.commit(meta(1), &[], &mut [0; 64]),
        Err(Error::InvalidRecord)
    );
    assert_eq!(
        history.commit(meta(1), &[0; 512], &mut [0; 64]),
        Err(Error::PayloadTooLarge)
    );
    assert_eq!(
        history.commit(meta(1), &payload(1), &mut [0; 31]),
        Err(Error::ScratchTooSmall)
    );
    let nor = history.into_partition();
    assert!(nor.trace.is_empty());

    let mut history = History::open(nor, ID, Retention::Preserve).unwrap();
    for id in 1..=3 {
        assert_eq!(
            history
                .commit(meta(id), &payload(id as u8), &mut [0; 33])
                .unwrap(),
            cursor(id)
        );
    }
    let stable = history.range().unwrap();
    assert_eq!(history.remaining_records(), Ok(Some(0)));
    assert_eq!(
        history.commit(meta(4), &payload(4), &mut [0; 64]),
        Err(Error::Full)
    );
    assert_eq!(history.range().unwrap(), stable);
    let snapshot = history.into_partition().snapshot();
    assert!(matches!(
        History::open(Nor::restore(&snapshot, SMALL), ID + 1, Retention::Preserve),
        Err(Error::WrongHistory)
    ));
    let mut history = History::open(
        Nor::restore(&snapshot, SMALL),
        ID,
        Retention::OverwriteOldest,
    )
    .unwrap();
    assert_eq!(
        history.read(
            Cursor {
                history_id: ID + 1,
                record_id: 1
            },
            &mut [0; 91]
        ),
        Err(Error::WrongHistory)
    );
    assert_eq!(
        history.commit(meta(4), &payload(4), &mut [0; 64]).unwrap(),
        cursor(4)
    );
    assert_eq!(history.range().unwrap().first, cursor(2));
    assert_eq!(history.read(cursor(1), &mut [0; 91]), Err(Error::Expired));
    for id in 2..=4 {
        assert_record(&mut history, id, &payload(id as u8), meta(id));
    }
}

fn cuts(trace: &[(Operation, usize)]) -> impl Iterator<Item = Cut> + '_ {
    trace
        .iter()
        .enumerate()
        .flat_map(|(operation, (_, len))| (0..=*len).map(move |bytes| Cut { operation, bytes }))
}

/// Observe actual byte prefixes at every mutation boundary, with no reliance
/// on private encode/decode or implementation branches. The 36-byte footer
/// crosses two 32-byte program units; every prefix is tested.
#[test]
fn every_first_batch_cut_reopens_and_only_complete_footer_is_readable() {
    let empty = Nor::memory(SMALL).snapshot();
    let mut baseline = History::open(Nor::restore(&empty, SMALL), ID, Retention::Preserve).unwrap();
    baseline.commit(meta(1), &payload(1), &mut [0; 64]).unwrap();
    let nor = baseline.into_partition();
    let trace = nor.trace.clone();
    assert_eq!(
        trace,
        [
            (Operation::Program, 64),
            (Operation::Program, 64),
            (Operation::Program, 32),
            (Operation::Program, 64),
        ]
    );
    let expected = nor.snapshot();
    for cut in cuts(&trace) {
        let mut nor = Nor::restore(&empty, SMALL);
        nor.cut = Some(cut);
        let mut history = History::open(nor, ID, Retention::Preserve).unwrap();
        assert!(
            matches!(
                history.commit(meta(1), &payload(1), &mut [0; 64]),
                Err(Error::WriteFailed {
                    cause: FlashError::Io,
                    ..
                })
            ),
            "cut {cut:?}"
        );
        assert_eq!(history.range(), Err(Error::NeedsReopen));
        assert_eq!(history.remaining_records(), Err(Error::NeedsReopen));
        assert_eq!(
            history.read(cursor(1), &mut [0; 91]),
            Err(Error::NeedsReopen)
        );
        assert_eq!(
            history.commit(meta(1), &payload(1), &mut [0; 64]),
            Err(Error::NeedsReopen)
        );
        let snapshot = history.into_partition().snapshot();
        let staged = snapshot[..HEADER] == expected[..HEADER];
        let committed = snapshot[448..448 + FOOTER] == expected[448..448 + FOOTER];
        let mut history =
            History::open(Nor::restore(&snapshot, SMALL), ID, Retention::Preserve).unwrap();
        let next = if staged || committed { 2 } else { 1 };
        let range = history.range().unwrap();
        assert!(!range.identity_ambiguous, "first write cut {cut:?}");
        assert_eq!(range.next, cursor(next), "cut {cut:?}");
        assert_eq!(history.remaining_records(), Ok(Some(4 - next as u32)));
        if committed {
            assert_record(&mut history, 1, &payload(1), meta(1));
        } else {
            assert_eq!(
                history.read(cursor(1), &mut [0; 91]),
                Err(if staged {
                    Error::Incomplete
                } else {
                    Error::NotCommitted
                }),
                "cut {cut:?}"
            );
        }
        assert_eq!(
            history.commit(meta(2), &payload(2), &mut [0; 64]).unwrap(),
            cursor(next)
        );
        assert_record(&mut history, next, &payload(2), meta(2));
    }
}

#[test]
fn every_circular_overwrite_cut_preserves_other_records_and_reopens() {
    let mut history = History::open(Nor::memory(SMALL), ID, Retention::OverwriteOldest).unwrap();
    for id in 1..=3 {
        history
            .commit(meta(id), &payload(id as u8), &mut [0; 64])
            .unwrap();
    }
    let full = history.into_partition().snapshot();
    let mut baseline =
        History::open(Nor::restore(&full, SMALL), ID, Retention::OverwriteOldest).unwrap();
    baseline.commit(meta(4), &payload(4), &mut [0; 64]).unwrap();
    let nor = baseline.into_partition();
    let trace = nor.trace.clone();
    let expected = nor.snapshot();
    let mut ambiguous_cases = 0;
    for cut in cuts(&trace) {
        let mut nor = Nor::restore(&full, SMALL);
        nor.cut = Some(cut);
        let mut history = History::open(nor, ID, Retention::OverwriteOldest).unwrap();
        let error = history
            .commit(meta(4), &payload(4), &mut [0; 64])
            .unwrap_err();
        assert!(matches!(
            error,
            Error::WriteFailed {
                cause: FlashError::Io,
                ..
            }
        ));
        if cut.operation == 0 {
            assert_eq!(
                error,
                Error::WriteFailed {
                    phase: WritePhase::Erase,
                    cause: FlashError::Io
                }
            );
        }
        let snapshot = history.into_partition().snapshot();
        let staged = snapshot[..HEADER] == expected[..HEADER];
        let committed = snapshot[448..448 + FOOTER] == expected[448..448 + FOOTER];
        let prior = snapshot[..HEADER + 91] == full[..HEADER + 91]
            && snapshot[448..448 + FOOTER] == full[448..448 + FOOTER];
        let ambiguous = !staged
            && !committed
            && snapshot[..HEADER] != full[..HEADER]
            && snapshot[448..448 + FOOTER] != full[448..448 + FOOTER]
            && snapshot[448..448 + FOOTER].iter().any(|byte| *byte != 0xff);
        let mut history = History::open(
            Nor::restore(&snapshot, SMALL),
            ID,
            Retention::OverwriteOldest,
        )
        .unwrap();
        let next = if staged || committed { 5 } else { 4 };
        let range = history.range().unwrap();
        assert_eq!(range.next, cursor(next), "cut {cut:?}");
        assert_eq!(range.identity_ambiguous, ambiguous, "cut {cut:?}");
        for id in 2..=3 {
            assert_record(&mut history, id, &payload(id as u8), meta(id));
        }
        if ambiguous {
            ambiguous_cases += 1;
            assert_eq!(history.remaining_records(), Err(Error::AmbiguousIdentity));
            assert_eq!(
                history.read(cursor(1), &mut [0; 91]),
                Err(Error::AmbiguousIdentity)
            );
            assert_eq!(
                history.read(cursor(4), &mut [0; 91]),
                Err(Error::AmbiguousIdentity)
            );
            assert_eq!(
                history.commit(meta(5), &payload(5), &mut [0; 64]),
                Err(Error::AmbiguousIdentity)
            );
            let nor = history.into_partition();
            assert!(nor.trace.is_empty());
            assert_eq!(nor.snapshot(), snapshot);
            continue;
        }
        assert_eq!(history.remaining_records(), Ok(None));
        if next == 5 {
            assert_eq!(history.read(cursor(1), &mut [0; 91]), Err(Error::Expired));
        } else if prior {
            assert_record(&mut history, 1, &payload(1), meta(1));
        } else {
            assert!(matches!(
                history.read(cursor(1), &mut [0; 91]),
                Err(Error::Incomplete | Error::Corrupt)
            ));
        }
        if committed {
            assert_record(&mut history, 4, &payload(4), meta(4));
        } else {
            assert_eq!(
                history.read(cursor(4), &mut [0; 91]),
                Err(if staged {
                    Error::Incomplete
                } else {
                    Error::NotCommitted
                }),
                "cut {cut:?}"
            );
        }
        assert_eq!(
            history.commit(meta(5), &payload(5), &mut [0; 64]).unwrap(),
            cursor(next)
        );
        assert_record(&mut history, next, &payload(5), meta(5));
    }
    assert!(ambiguous_cases > 0);
}

#[test]
fn damaged_header_data_or_footer_never_aliases_previous_committed_id() {
    let mut history = History::open(Nor::memory(SMALL), ID, Retention::Preserve).unwrap();
    history.commit(meta(1), &payload(1), &mut [0; 64]).unwrap();
    let pristine = history.into_partition().snapshot();
    for (offset, error) in [
        (24, Error::Corrupt),
        (HEADER + 4, Error::Corrupt),
        (448 + 28, Error::Incomplete),
    ] {
        let mut image = pristine.clone();
        image[offset] ^= 0x01;
        let mut history =
            History::open(Nor::restore(&image, SMALL), ID, Retention::Preserve).unwrap();
        assert_eq!(history.range().unwrap().next, cursor(2));
        assert_eq!(history.read(cursor(1), &mut [0; 91]), Err(error));
        assert_eq!(
            history.commit(meta(2), &payload(2), &mut [0; 64]).unwrap(),
            cursor(2)
        );
    }
}

#[test]
fn dual_damaged_identity_disables_writes_without_hiding_known_records() {
    for (count, damaged) in [(1, 1), (3, 2), (3, 3)] {
        let mut history = History::open(Nor::memory(SMALL), ID, Retention::Preserve).unwrap();
        for id in 1..=count {
            history
                .commit(meta(id), &payload(id as u8), &mut [0; 64])
                .unwrap();
        }
        let mut image = history.into_partition().snapshot();
        let offset = (damaged as usize - 1) * SMALL.erase_size as usize;
        image[offset + 24] ^= 1;
        image[offset + 448 + 28] ^= 1;
        let mut history =
            History::open(Nor::restore(&image, SMALL), ID, Retention::Preserve).unwrap();
        assert!(history.range().unwrap().identity_ambiguous);
        assert_eq!(
            history.read(cursor(damaged), &mut [0; 91]),
            Err(Error::AmbiguousIdentity)
        );
        for id in (1..=count).filter(|id| *id != damaged) {
            assert_record(&mut history, id, &payload(id as u8), meta(id));
        }
        assert_eq!(
            history.commit(meta(count + 1), &payload(9), &mut [0; 64]),
            Err(Error::AmbiguousIdentity)
        );
        let nor = history.into_partition();
        assert!(nor.trace.is_empty());
        assert_eq!(nor.snapshot(), image);
    }
}
