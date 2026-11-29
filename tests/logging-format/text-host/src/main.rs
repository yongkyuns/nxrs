//! Host control using the actual production formatter. Firmware costs are measured separately.
use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

struct CountAlloc;
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
unsafe impl GlobalAlloc for CountAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        System.dealloc(pointer, layout)
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        System.realloc(pointer, layout, size)
    }
}
#[global_allocator]
static ALLOCATOR: CountAlloc = CountAlloc;

struct Capture {
    bytes: [u8; 4096],
    len: usize,
    records: usize,
}
static CAPTURE: Mutex<Capture> = Mutex::new(Capture {
    bytes: [0; 4096],
    len: 0,
    records: 0,
});

#[derive(Debug)]
#[allow(dead_code)]
enum State {
    Online { attempts: u8, registered: bool },
}

fn main() {
    let rich = std::env::args().nth(1).as_deref() == Some("rich");
    let before_install = ALLOCATIONS.load(Ordering::Relaxed);
    logging::install(log::LevelFilter::Trace, |_, line| {
        let mut capture = CAPTURE.lock().unwrap();
        let start = capture.len;
        let end = start + line.as_bytes().len();
        capture.bytes[start..end].copy_from_slice(line.as_bytes());
        capture.len = end;
        capture.records += 1;
    })
    .unwrap();
    let setup_allocations = ALLOCATIONS.load(Ordering::Relaxed) - before_install;

    let seq = black_box(42u32);
    let sat = black_box(12u8);
    let rssi = black_box(-73i32);
    let uptime = black_box(10_000_000_001u64);
    let lat = black_box(43.6426f64);
    let hdop = black_box(0.85f32);
    let state = black_box(State::Online {
        attempts: 3,
        registered: true,
    });
    let tag = black_box("net-ready");
    let before_records = ALLOCATIONS.load(Ordering::Relaxed);
    log::info!(target: "logging-study", "link online");
    log::info!(target: "logging-study", "seq={seq} sat={sat} rssi={rssi} uptime={uptime}");
    if rich {
        log::info!(target: "logging-study", "lat={lat} hdop={hdop}");
        log::info!(target: "logging-study", "state={state:?}");
        log::info!(target: "logging-study", "tag={tag}");
    }
    let record_allocations = ALLOCATIONS.load(Ordering::Relaxed) - before_records;
    let capture = CAPTURE.lock().unwrap();
    std::io::stdout()
        .lock()
        .write_all(&capture.bytes[..capture.len])
        .unwrap();
    eprintln!(
        "{{\"records\":{},\"bytes\":{},\"setup_allocations\":{},\"record_allocations\":{}}}",
        capture.records, capture.len, setup_allocations, record_allocations
    );
    assert_eq!(record_allocations, 0);
}
