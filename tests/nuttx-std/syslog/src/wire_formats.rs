//! Measure the standard log codecs and real bounded publisher on NuttX.
use super::{
    ALLOCATOR, ITERATIONS, STACK, check_native_requests, drain, native_requests, syslog_write,
};
use logging::wire::{SYSLOG_CHUNK_BYTES, protobuf_frame, syslog_frame};
use os::execution::probe::snapshot;
use std::hint::black_box;
use std::io::{self, Read, Write};
use std::thread;
use std::time::{Duration, Instant};
use telemetry::publication::Publisher;

const FRAME_BYTES: usize = 288;

#[derive(Default)]
struct Sink(usize);

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        black_box(bytes);
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn publish<F: AsRef<[u8]>>(
    publisher: &mut Publisher<(), F>,
    sink: &mut Sink,
    now: Instant,
    build: impl FnOnce() -> io::Result<Option<F>>,
) {
    let deadline = now + Duration::from_secs(3);
    assert!(publisher.try_frame(deadline, build).unwrap());
    assert!(
        publisher
            .service(sink, now, deadline, |_| unreachable!())
            .unwrap()
    );
}

fn check_window<F: AsRef<[u8]> + Send + 'static>(
    label: &'static str,
    length: usize,
    encode: impl Fn(&[u8]) -> io::Result<Option<F>> + Send + 'static,
) {
    let (size, elapsed, stack, native) = thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            let data = [0xff; SYSLOG_CHUNK_BYTES];
            let input = &data[..length];
            let first_native = native_requests();
            let first_rust = ALLOCATOR.snapshot();
            let expected = encode(black_box(input)).unwrap().unwrap();
            let size = expected.as_ref().len();
            assert_eq!(
                size,
                if label == "json" {
                    72 + 2 * length
                } else {
                    17 + length
                }
            );
            check_native_requests(first_native);
            ALLOCATOR
                .snapshot()
                .no_allocator_calls_since(first_rust)
                .unwrap();
            let mut publisher = Publisher::default();
            let mut sink = Sink::default();
            let now = Instant::now();
            let before = snapshot().unwrap();
            let native_before = native_requests();
            let rust_before = ALLOCATOR.snapshot();
            let start = Instant::now();
            for _ in 0..ITERATIONS {
                publish(&mut publisher, &mut sink, now, || encode(black_box(input)));
            }
            let elapsed = start.elapsed();
            check_native_requests(native_before);
            ALLOCATOR
                .snapshot()
                .no_allocator_calls_since(rust_before)
                .unwrap();
            assert_eq!(sink.0, size * ITERATIONS);
            let after = snapshot().unwrap();
            assert_eq!(before.heap.used_bytes, after.heap.used_bytes);
            let stack = after.stack.unwrap();
            assert!(stack.used_high_water_bytes * 100 <= stack.reserved_bytes * 85);
            (
                size,
                elapsed,
                stack.used_high_water_bytes,
                native_before.is_some(),
            )
        })
        .unwrap()
        .join()
        .unwrap();
    println!(
        "LOG_WIRE mode={label} raw={length} bytes={size} count={ITERATIONS} elapsed_us={} stack_used={stack} rust_allocator_calls=0 native_requests={}",
        elapsed.as_micros(),
        if native { "0" } else { "unmeasured" }
    );
}

fn native_ring<F: AsRef<[u8]>>(
    reader: &mut impl Read,
    label: &str,
    encode: impl Fn(&mut dyn Read) -> io::Result<Option<F>>,
) {
    let _ = drain(reader);
    let bytes = [b'l'; SYSLOG_CHUNK_BYTES];
    let mut publisher = Publisher::default();
    let mut sink = Sink::default();
    let now = Instant::now();
    let native = native_requests();
    let rust = ALLOCATOR.snapshot();
    let start = Instant::now();
    for _ in 0..ITERATIONS {
        // Inject an exact known fragment into the actual native ring. The
        // production RAMLOG reader, codec and publisher then consume it.
        assert_eq!(
            unsafe { syslog_write(bytes.as_ptr(), bytes.len()) },
            bytes.len() as isize
        );
        publish(&mut publisher, &mut sink, now, || encode(reader));
    }
    let elapsed = start.elapsed();
    check_native_requests(native);
    ALLOCATOR.snapshot().no_allocator_calls_since(rust).unwrap();
    assert!(drain(reader).is_empty());
    assert_eq!(sink.0, ITERATIONS * if label == "json" { 264 } else { 113 });
    println!(
        "LOG_RING mode={label} raw={} bytes={} count={ITERATIONS} elapsed_us={} rust_allocator_calls=0 native_requests={}",
        SYSLOG_CHUNK_BYTES,
        sink.0 / ITERATIONS,
        elapsed.as_micros(),
        if native.is_some() { "0" } else { "unmeasured" }
    );
}

pub(super) fn compare(reader: &mut impl Read) {
    for length in [8, 32, 64, 96] {
        check_window("json", length, |input| {
            syslog_frame::<FRAME_BYTES>(u64::MAX, |out| {
                out[..input.len()].copy_from_slice(input);
                Ok(input.len())
            })
        });
        check_window("protobuf", length, |input| {
            protobuf_frame::<FRAME_BYTES>(u64::MAX, |out| {
                out[..input.len()].copy_from_slice(input);
                Ok(input.len())
            })
        });
    }
    native_ring(reader, "json", |source| {
        syslog_frame::<FRAME_BYTES>(u64::MAX, |out| source.read(out))
    });
    native_ring(reader, "protobuf", |source| {
        protobuf_frame::<FRAME_BYTES>(u64::MAX, |out| source.read(out))
    });
}
