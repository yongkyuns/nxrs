//! Host-only transport witness. TLS state is per thread; no NuttX/ISR claim.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::RefCell;
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

#[path = "../workload.rs"]
mod workload;

struct CountAlloc;
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
unsafe impl GlobalAlloc for CountAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        System.dealloc(pointer, layout);
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        System.realloc(pointer, layout, size)
    }
}
#[global_allocator]
static ALLOCATOR: CountAlloc = CountAlloc;

const FRAME_CAPACITY: usize = 128;
struct Frame {
    encoder: defmt::Encoder,
    bytes: [u8; FRAME_CAPACITY],
    len: usize,
    active: bool,
    overflow: bool,
}
thread_local! {
    static FRAME: RefCell<Frame> = const { RefCell::new(Frame {
        encoder: defmt::Encoder::new(), bytes: [0; FRAME_CAPACITY],
        len: 0, active: false, overflow: false,
    }) };
}
struct Capture {
    bytes: [u8; 4096],
    len: usize,
    records: usize,
    dropped: usize,
    limit: usize,
}
static CAPTURE: Mutex<Capture> = Mutex::new(Capture {
    bytes: [0; 4096],
    len: 0,
    records: 0,
    dropped: 0,
    limit: 4096,
});

fn stage<'a>(
    bytes: &'a mut [u8],
    len: &'a mut usize,
    overflow: &'a mut bool,
) -> impl FnMut(&[u8]) + 'a {
    move |part| {
        if part.len() > bytes.len() - *len {
            *overflow = true;
        }
        if !*overflow {
            bytes[*len..*len + part.len()].copy_from_slice(part);
            *len += part.len();
        }
    }
}

#[defmt::global_logger]
struct Logger;

// Each thread owns its encoder between acquire/release. Only completed frames
// enter the shared capture, under one ordinary host mutex. This is deliberately
// not an interrupt-safe embedded logger and must not be reused as one.
unsafe impl defmt::Logger for Logger {
    fn acquire() {
        FRAME.with(|frame| {
            let mut frame = frame.borrow_mut();
            assert!(!frame.active, "recursive logging");
            frame.active = true;
            frame.len = 0;
            frame.overflow = false;
            let Frame {
                encoder,
                bytes,
                len,
                overflow,
                ..
            } = &mut *frame;
            encoder.start_frame(stage(bytes, len, overflow));
        });
    }
    unsafe fn write(part: &[u8]) {
        FRAME.with(|frame| {
            let mut frame = frame.borrow_mut();
            assert!(frame.active);
            let Frame {
                encoder,
                bytes,
                len,
                overflow,
                ..
            } = &mut *frame;
            encoder.write(part, stage(bytes, len, overflow));
        });
    }
    unsafe fn release() {
        FRAME.with(|frame| {
            let mut frame = frame.borrow_mut();
            assert!(frame.active);
            let Frame {
                encoder,
                bytes,
                len,
                overflow,
                ..
            } = &mut *frame;
            encoder.end_frame(stage(bytes, len, overflow));
            let mut capture = CAPTURE.lock().unwrap();
            if frame.overflow || frame.len > capture.limit - capture.len {
                capture.dropped += 1;
            } else {
                let start = capture.len;
                let end = start + frame.len;
                capture.bytes[start..end].copy_from_slice(&frame.bytes[..frame.len]);
                capture.len = end;
                capture.records += 1;
            }
            frame.active = false;
        });
    }
    unsafe fn flush() {
        // Destination is in-memory capture. No asynchronous output is pending.
    }
}

fn main() {
    let case = std::env::args().nth(1).unwrap_or_else(|| "scalar".into());
    let before = ALLOCATIONS.load(Ordering::Relaxed);
    match case.as_str() {
        "scalar" => workload::scalar(),
        "rich" => workload::rich(),
        "oversize" => {
            let oversized: &[u8] = &[0x41u8; 256];
            defmt::info!("oversize={=[u8]}", oversized);
            workload::scalar();
        }
        "full" => {
            CAPTURE.lock().unwrap().limit = 1;
            workload::scalar();
            CAPTURE.lock().unwrap().limit = 4096;
            workload::scalar();
        }
        "concurrent" => {
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    let barrier = barrier.clone();
                    std::thread::spawn(move || {
                        barrier.wait();
                        for _ in 0..16 {
                            workload::rich();
                        }
                    })
                })
                .collect();
            for worker in workers {
                worker.join().unwrap();
            }
        }
        _ => panic!("unknown case"),
    }
    let allocations = ALLOCATIONS.load(Ordering::Relaxed) - before;
    let capture = CAPTURE.lock().unwrap();
    std::io::stdout()
        .lock()
        .write_all(&capture.bytes[..capture.len])
        .unwrap();
    eprintln!("{{\"records\":{},\"bytes\":{},\"dropped\":{},\"allocation_calls\":{},\"allocation_scope\":\"{}\"}}",
        capture.records, capture.len, capture.dropped, allocations,
        if case == "concurrent" { "thread-setup-and-record-production" } else { "record-production" });
    if case != "concurrent" {
        assert_eq!(allocations, 0);
    }
}
