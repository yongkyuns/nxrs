//! Count host Rust allocator calls across the real history operations.
//! The fixed NOR model uses host stack memory. Native heap and stack use are
//! separately qualified on the target.
#![forbid(unsafe_code)]

use flash::{Error as FlashError, Geometry, Partition};
use nxrs_allocation_probe::{begin_measurement, Tracking};
use recording::{Error, Gap, History, RecordMeta, Retention, WritePhase};
use std::alloc::System;
use std::mem::size_of;

#[global_allocator]
static ALLOCATOR: Tracking<System> = Tracking::new(System);

const SECTOR: usize = 4096;
const CAPACITY: usize = 3 * SECTOR;
const UNIT: usize = 256;

struct Nor {
    bytes: [u8; CAPACITY],
    fail_erase: bool,
}

impl Partition for Nor {
    fn geometry(&self) -> Geometry {
        Geometry {
            capacity: CAPACITY as u32,
            program_size: UNIT as u32,
            erase_size: SECTOR as u32,
        }
    }

    fn read(&mut self, offset: u32, output: &mut [u8]) -> Result<(), FlashError> {
        let start = offset as usize;
        output.copy_from_slice(&self.bytes[start..start + output.len()]);
        Ok(())
    }

    fn program(&mut self, offset: u32, data: &[u8]) -> Result<(), FlashError> {
        let start = offset as usize;
        assert!(start.is_multiple_of(UNIT));
        assert!(data.len().is_multiple_of(UNIT));
        let target = &mut self.bytes[start..start + data.len()];
        assert!(target
            .iter()
            .zip(data)
            .all(|(old, new)| *old & *new == *new));
        target.copy_from_slice(data);
        Ok(())
    }

    fn erase(&mut self, offset: u32, length: u32) -> Result<(), FlashError> {
        if self.fail_erase {
            self.fail_erase = false;
            return Err(FlashError::Io);
        }
        let start = offset as usize;
        assert!(start.is_multiple_of(SECTOR));
        assert!(length as usize == SECTOR);
        self.bytes[start..start + SECTOR].fill(0xff);
        Ok(())
    }
}

fn path() {
    let nor = Nor {
        bytes: [0xff; CAPACITY],
        fail_erase: false,
    };
    let mut history = History::open(nor, 1, Retention::OverwriteOldest).unwrap();
    let mut scratch = [0; UNIT];
    let payload = [0x51; 22 * 164];
    let mut output = [0; 22 * 164];
    let meta = RecordMeta {
        stream_id: 1,
        first_sample: 0,
        sample_count: 22 * 320,
        missing_before: Gap::None,
        timestamp_us: 123,
        payload_format: 1,
        payload_version: 1,
    };
    let first = history.range().unwrap().next;
    for sequence in 0..6 {
        let mut record_meta = meta;
        record_meta.first_sample = sequence * u64::from(meta.sample_count);
        let cursor = history.commit(record_meta, &payload, &mut scratch).unwrap();
        assert_eq!(history.read(cursor, &mut output).unwrap().meta, record_meta);
        assert_eq!(output, payload);
    }
    assert_eq!(history.read(first, &mut output), Err(Error::Expired));
    let mut nor = history.into_partition();
    nor.fail_erase = true;
    let mut history = History::open(nor, 1, Retention::OverwriteOldest).unwrap();
    assert_eq!(history.range().unwrap().next.record_id, 7);
    assert_eq!(
        history.commit(meta, &payload, &mut scratch),
        Err(Error::WriteFailed {
            phase: WritePhase::Erase,
            cause: FlashError::Io,
        })
    );
    assert_eq!(history.range(), Err(Error::NeedsReopen));
    let mut history =
        History::open(history.into_partition(), 1, Retention::OverwriteOldest).unwrap();
    let next = history.commit(meta, &payload, &mut scratch).unwrap();
    assert_eq!(next.record_id, 7);
}

fn main() {
    begin_measurement();
    println!("HISTORY_STATE_BYTES {}", size_of::<History<()>>());
    assert!(size_of::<History<()>>() <= 64);
    for phase in ["first", "repeated"] {
        let before = ALLOCATOR.snapshot();
        path();
        let after = ALLOCATOR.snapshot();
        after.no_allocator_calls_since(before).unwrap();
        after.report(before, "recording", "history", phase);
    }
}
