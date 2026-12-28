//! Exercise the native syslog call and the production logger on NuttX.
use log::LevelFilter;
use nxrs_allocation_probe::Tracking;
use os::execution::probe::snapshot;
use os::syslog::Priority;
use std::alloc::System;
use std::io::{self, Read};
use std::sync::mpsc::sync_channel;
use std::thread;
use std::time::Instant;

mod format_parity;
mod formats;
mod wire_formats;

const ITERATIONS: usize = 10_000;
const STACK: usize = 16 * 1024;

#[global_allocator]
static ALLOCATOR: Tracking<System> = Tracking::new(System);

// The previous raw publication is a test-only comparison, using identical
// message bytes and the same native RAMLOG channel.
unsafe extern "C" {
    fn syslog_write(bytes: *const u8, len: usize) -> isize;
    fn syslog_probe_heap_requests(counts: *mut u64) -> bool;
    fn syslog_probe_kernel_control() -> bool;
}

fn native_requests() -> Option<[u64; 2]> {
    let mut counts = [0; 2];
    // SAFETY: the fixture supplies storage for both native counters.
    unsafe { syslog_probe_heap_requests(counts.as_mut_ptr()) }.then_some(counts)
}

fn check_native_requests(before: Option<[u64; 2]>) {
    assert_eq!(
        before,
        native_requests(),
        "native heap request during logging"
    );
}

fn native_positive_control() {
    let Some(before) = native_requests() else {
        return;
    };
    // SAFETY: this is a deliberately transient native allocation.
    unsafe {
        let pointer = libc::malloc(std::hint::black_box(37));
        assert!(!pointer.is_null());
        std::hint::black_box(pointer);
        libc::free(pointer);
    }
    let after = native_requests().unwrap();
    assert!(
        after[0] > before[0],
        "user allocation escaped native counting"
    );
    // SAFETY: the C fixture owns the complete kernel allocation lifetime.
    assert!(unsafe { syslog_probe_kernel_control() });
    let kernel_after = native_requests().unwrap();
    assert!(kernel_after[0] > after[0] || kernel_after[1] > after[1]);
    println!(
        "SYSLOG_NATIVE_CONTROL user_requests={} kernel_requests={}",
        after[0] - before[0],
        kernel_after[1] - after[1]
    );
}

fn drain(reader: &mut impl Read) -> Vec<u8> {
    let mut result = Vec::with_capacity(4096);
    let mut bytes = [0; 96];
    loop {
        match reader.read(&mut bytes) {
            Ok(n) if n > 0 => result.extend_from_slice(&bytes[..n]),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
            other => panic!("log read: {other:?}"),
        }
        assert!(result.len() <= 4096);
    }
    result
}

fn measure(label: &'static str, size: usize, write: impl Fn(&[u8]) + Send + 'static) {
    let result = thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            let mut message = [b'x'; 256];
            message[size - 1] = b'\n';
            let message = &message[..size];
            write(message);
            let before = snapshot().unwrap();
            let start = Instant::now();
            for _ in 0..ITERATIONS {
                write(std::hint::black_box(message));
            }
            let elapsed = start.elapsed();
            let after = snapshot().unwrap();
            assert_eq!(
                before.heap.used_bytes, after.heap.used_bytes,
                "retained heap changed"
            );
            let stack = after.stack.expect("stack coloration");
            assert!(stack.used_high_water_bytes * 100 <= stack.reserved_bytes * 85);
            (elapsed, after.heap.used_bytes, stack)
        })
        .unwrap()
        .join()
        .unwrap();
    println!(
        "SYSLOG_BENCH mode={label} bytes={size} count={ITERATIONS} elapsed_us={} heap_used={} stack_used={} stack_reserved={}",
        result.0.as_micros(),
        result.1,
        result.2.used_high_water_bytes,
        result.2.reserved_bytes
    );
}

fn minimum_stack() {
    let stack = thread::Builder::new()
        .stack_size(3584)
        .spawn(|| {
            // The playback acquisition worker logs one bounded startup line.
            let payload = [b'x'; 256];
            log::info!(target: "imu::playback", "{}", std::str::from_utf8(&payload).unwrap());
            snapshot().unwrap().stack.expect("stack coloration")
        })
        .unwrap()
        .join()
        .unwrap();
    assert!(
        stack.used_high_water_bytes * 100 <= stack.reserved_bytes * 85,
        "logging does not fit the smallest tracker worker"
    );
    println!(
        "SYSLOG_MIN_STACK used={} reserved={}",
        stack.used_high_water_bytes, stack.reserved_bytes
    );
}

fn concurrent(reader: &mut impl Read) {
    let _ = drain(reader);
    for _ in 0..20 {
        // One FIFO per direction preserves the peer's readiness notification
        // even if the peer is preempted before receiving it. A shared native
        // condition-variable semaphore can lose a wake across barrier generations.
        let (a_ready, a_wait) = sync_channel(1);
        let (b_ready, b_wait) = sync_channel(1);
        let workers =
            [(b'A', a_ready, b_wait), (b'B', b_ready, a_wait)].map(|(tag, ready, peer)| {
                thread::Builder::new()
                    .stack_size(STACK)
                    .spawn(move || {
                        let mut message = [tag; 256];
                        for index in 0..4 {
                            message[0] = b'0' + index;
                            message[255] = b'\n';
                            ready.send(()).unwrap();
                            peer.recv().unwrap();
                            os::syslog::write(Priority::Info, &message).unwrap();
                        }
                    })
                    .unwrap()
            });
        for worker in workers {
            worker.join().unwrap();
        }
        let bytes = drain(reader);
        for tag in [b'A', b'B'] {
            for index in 0..4 {
                let mut expected = [tag; 256];
                expected[0] = b'0' + index;
                expected[255] = b'\n';
                assert_eq!(
                    bytes
                        .windows(expected.len())
                        .filter(|part| *part == expected)
                        .count(),
                    1,
                    "missing or interleaved native message"
                );
            }
        }
    }
}

fn main() {
    let argument = std::env::args().nth(1);
    let raw = argument.as_deref() == Some("raw");
    if argument.as_deref() == Some("allocations") {
        assert!(
            native_requests().is_some(),
            "native request instrumentation required"
        );
    }
    native_positive_control();
    if raw {
        os::syslog::prepare().unwrap();
        // The previous application used the same bounded formatter with a
        // boxed log callback that made the raw native write.
        logging::install(LevelFilter::Info, |_, line| {
            let bytes = line.as_bytes();
            assert_eq!(
                unsafe { syslog_write(bytes.as_ptr(), bytes.len()) },
                bytes.len() as isize
            );
        })
        .unwrap();
    } else {
        let before = native_requests();
        let rust_before = ALLOCATOR.snapshot();
        logging::init(LevelFilter::Info).unwrap();
        check_native_requests(before);
        ALLOCATOR
            .snapshot()
            .no_allocator_calls_since(rust_before)
            .unwrap();
    }
    let mut reader = logging::open_system_log().unwrap();
    assert_eq!(
        logging::open_system_log().unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    let startup = drain(&mut reader);
    assert!(
        startup
            .windows(b"syslog: RAM log online".len())
            .any(|w| w == b"syslog: RAM log online")
    );
    let before = native_requests();
    let rust_before = ALLOCATOR.snapshot();
    log::warn!(target: "probe", "literal %n %s café");
    check_native_requests(before);
    ALLOCATOR
        .snapshot()
        .no_allocator_calls_since(rust_before)
        .unwrap();
    let text = drain(&mut reader);
    let expected = "[WARN probe] literal %n %s café\n".as_bytes();
    assert!(text.windows(expected.len()).any(|w| w == expected));
    for size in [32, 128, 256] {
        measure("raw", size, |message| {
            assert_eq!(
                unsafe { syslog_write(message.as_ptr(), message.len()) },
                message.len() as isize
            );
        });
        measure("unix", size, |message| {
            os::syslog::write(Priority::Info, message).unwrap()
        });
        // This path also formats the real Rust log record before native syslog.
        measure(
            if raw { "raw-facade" } else { "facade" },
            size,
            |message| log::info!(target: "probe", "{}", std::str::from_utf8(&message[..message.len()-1]).unwrap()),
        );
    }
    if !raw {
        let before = ALLOCATOR.snapshot();
        let control = Box::new(std::hint::black_box([0u8; 32]));
        std::hint::black_box(&control);
        drop(control);
        let after = ALLOCATOR.snapshot();
        assert!(after.alloc > before.alloc && after.dealloc > before.dealloc);
        formats::compare_all(&mut reader);
        wire_formats::compare(&mut reader);
        let native_before = native_requests();
        let rust_before = ALLOCATOR.snapshot();
        format_parity::check();
        check_native_requests(native_before);
        ALLOCATOR
            .snapshot()
            .no_allocator_calls_since(rust_before)
            .unwrap();
        println!("SYSLOG_FORMAT_PARITY PASS");
    }
    minimum_stack();
    concurrent(&mut reader);
    drop(reader);
    drop(logging::open_system_log().unwrap());
    println!("SYSLOG_PROBE PASS concurrent_messages=160 rounds=20");
}
