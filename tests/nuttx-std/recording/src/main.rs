use flash::{Geometry, Partition};
use recording::{Cursor, Gap, History, RecordMeta, Retention};

const HISTORY_ID: u64 = 0x4c41_4252_4543_3031;
const LAB_BYTES: u32 = 64 * 1024;
const ERASE_SIZE: u32 = 4096;
const PROGRAM_SIZE: u32 = 256;
const META: RecordMeta = RecordMeta {
    stream_id: 1,
    first_sample: 320,
    sample_count: 320,
    missing_before: Gap::Known(320),
    timestamp_us: 20_000,
    payload_format: 1,
    payload_version: 1,
};
const CURSOR: Cursor = Cursor {
    history_id: HISTORY_ID,
    record_id: 1,
};

#[repr(align(4))]
struct DmaBuffer([u8; 768]);

fn payload() -> DmaBuffer {
    let mut bytes = DmaBuffer([0; 768]);
    for (index, byte) in bytes.0.iter_mut().enumerate() {
        *byte = (index as u8).wrapping_mul(29).wrapping_add(73);
    }
    bytes
}

// Fixture-only registration of a dedicated partition on the existing board MTD.
// No file system or product shares the lab's last 64 KiB of external QSPI.
#[cfg(target_os = "nuttx")]
fn register_lab() {
    use std::ffi::{c_char, c_int, c_uint};
    use std::sync::Mutex;

    static REGISTERED: Mutex<bool> = Mutex::new(false);
    const DEVICE: &std::ffi::CStr = c"/dev/nxrs-recording-lab";
    const PARENT: &std::ffi::CStr = c"/dev/mtdqspi0";
    const FIRST_BLOCK: i64 = (0x7f0000 / PROGRAM_SIZE) as i64;
    const BLOCKS: i64 = (LAB_BYTES / PROGRAM_SIZE) as i64;

    // The profile requires FS_LARGEFILE: NuttX declares off_t as int64_t
    // and mode_t as unsigned int.
    unsafe extern "C" {
        fn register_mtdpartition(
            partition: *const c_char,
            mode: c_uint,
            parent: *const c_char,
            firstblock: i64,
            nblocks: i64,
        ) -> c_int;
    }

    // Flat built-in commands share this fixture's state until reboot. Only
    // reuse a partition registered by this fixture, never an unexpected node.
    let mut registered = REGISTERED.lock().unwrap();
    if *registered {
        return;
    }
    match std::fs::metadata(DEVICE.to_str().unwrap()) {
        Ok(_) => panic!("lab MTD already registered by another owner"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => panic!("lab MTD stat: {error}"),
    }
    // SAFETY: both strings are static, types match the profile's large-file
    // NuttX ABI and the fixed region is reserved exclusively by this fixture.
    let status = unsafe {
        register_mtdpartition(DEVICE.as_ptr(), 0o600, PARENT.as_ptr(), FIRST_BLOCK, BLOCKS)
    };
    assert_eq!(status, 0, "register lab MTD partition");
    *registered = true;
}

#[cfg(not(target_os = "nuttx"))]
fn register_lab() {
    panic!("recording qualification requires the nRF5340 lab profile");
}

fn open_lab() -> impl Partition {
    let partition = flash::open().expect("open lab NOR");
    assert_eq!(
        partition.geometry(),
        Geometry {
            capacity: LAB_BYTES,
            program_size: PROGRAM_SIZE,
            erase_size: ERASE_SIZE,
        },
        "unexpected lab partition geometry"
    );
    partition
}

fn check_record(history: &mut History<impl Partition>) {
    let mut observed = DmaBuffer([0; 768]);
    let record = history
        .read(CURSOR, &mut observed.0)
        .expect("read committed batch");
    assert_eq!(record.cursor, CURSOR);
    assert_eq!(record.meta, META);
    assert_eq!(record.len, observed.0.len());
    assert_eq!(observed.0, payload().0);
    let range = history.range().unwrap();
    assert_eq!(range.first, CURSOR);
    assert_eq!(range.next.record_id, 2);
    assert!(!range.identity_ambiguous);
}

fn main() {
    let format = match std::env::args().nth(1).as_deref() {
        Some("format-lab") => true,
        Some("check-lab") => false,
        _ => {
            println!("recording_qualification format-lab | check-lab");
            return;
        }
    };
    register_lab();
    if format {
        let mut partition = open_lab();
        partition
            .erase(0, LAB_BYTES)
            .expect("format only the lab partition");
        let mut history = History::open(partition, HISTORY_ID, Retention::Preserve).unwrap();
        assert_eq!(history.range().unwrap().next, CURSOR);
        assert_eq!(history.remaining_records().unwrap(), Some(16));
        let mut scratch = DmaBuffer([0; 768]);
        assert_eq!(
            history.commit(META, &payload().0, &mut scratch.0).unwrap(),
            CURSOR
        );
        check_record(&mut history);
        drop(history.into_partition());
    }
    let mut history =
        History::open(open_lab(), HISTORY_ID, Retention::Preserve).expect("reopen lab history");
    check_record(&mut history);
    assert_eq!(history.remaining_records().unwrap(), Some(15));
    println!("RECORDING LAB PASS bytes=768 records=1");
}
