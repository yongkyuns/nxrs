//! Compare equal rendered records through native and Rust formatting.
use super::{ALLOCATOR, ITERATIONS, STACK, check_native_requests, drain, native_requests};
use os::execution::probe::snapshot;
use std::hint::black_box;
use std::io::Read;
use std::thread;
use std::time::Instant;
use text::FixedDecimal;

const PRIORITY: libc::c_int = libc::LOG_USER | libc::LOG_INFO;
const PREFIX: &str = "[INFO probe] ";
static TEXT: [u8; 242] = [b'x'; 242];

fn measure(case: &str, mode: &str, bytes: usize, emit: impl Fn() + Send + 'static) {
    let (elapsed, heap, stack, native_measured) = thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            emit_without_rust_allocations(&emit);
            let before = snapshot().unwrap();
            let native_before = native_requests();
            let alloc_before = ALLOCATOR.snapshot();
            let start = Instant::now();
            for _ in 0..ITERATIONS {
                emit();
            }
            let elapsed = start.elapsed();
            ALLOCATOR
                .snapshot()
                .no_allocator_calls_since(alloc_before)
                .unwrap();
            check_native_requests(native_before);
            let after = snapshot().unwrap();
            assert_eq!(before.heap.used_bytes, after.heap.used_bytes);
            let stack = after.stack.expect("stack coloration");
            assert!(stack.used_high_water_bytes * 100 <= stack.reserved_bytes * 85);
            (
                elapsed,
                after.heap.used_bytes,
                stack,
                native_before.is_some(),
            )
        })
        .unwrap()
        .join()
        .unwrap();
    println!(
        "SYSLOG_FORMAT case={case} mode={mode} bytes={bytes} count={ITERATIONS} elapsed_us={} heap_used={} stack_used={} stack_reserved={} rust_allocator_calls=0 native_requests={}",
        elapsed.as_micros(),
        heap,
        stack.used_high_water_bytes,
        stack.reserved_bytes,
        if native_measured { "0" } else { "unmeasured" }
    );
}

fn emit_without_rust_allocations(emit: impl FnOnce()) {
    let native_before = native_requests();
    let before = ALLOCATOR.snapshot();
    emit();
    check_native_requests(native_before);
    ALLOCATOR
        .snapshot()
        .no_allocator_calls_since(before)
        .unwrap();
}

fn compare<T: Copy + Send + 'static>(
    reader: &mut impl Read,
    case: &str,
    value: T,
    expected_body: &str,
    native: impl Fn(T) + Copy + Send + 'static,
    rust: impl Fn(T) + Copy + Send + 'static,
) {
    // Independent expected text, tested through the real retained byte stream
    // before timing. The native CPU prefix on SMP is common to both routes.
    let expected = format!("{PREFIX}{expected_body}\n");
    let _ = drain(reader);
    emit_without_rust_allocations(|| native(black_box(value)));
    let actual = drain(reader);
    assert!(
        actual.ends_with(expected.as_bytes()),
        "{case} native: {actual:?}"
    );
    emit_without_rust_allocations(|| rust(black_box(value)));
    let actual = drain(reader);
    assert!(
        actual.ends_with(expected.as_bytes()),
        "{case} Rust: {actual:?}"
    );
    measure(case, "native", expected.len(), move || {
        native(black_box(value))
    });
    measure(case, "rust", expected.len(), move || rust(black_box(value)));
}

fn compare_fixed<T: Copy + Send + 'static>(
    reader: &mut impl Read,
    case: &str,
    value: T,
    expected_body: &str,
    fixed: impl Fn(T) + Copy + Send + 'static,
) {
    let expected = format!("{PREFIX}{expected_body}\n");
    let _ = drain(reader);
    emit_without_rust_allocations(|| fixed(black_box(value)));
    let actual = drain(reader);
    assert!(
        actual.ends_with(expected.as_bytes()),
        "{case} fixed: {actual:?}"
    );
    measure(case, "fixed", expected.len(), move || {
        fixed(black_box(value))
    });
}

pub(super) fn compare_all(reader: &mut impl Read) {
    for (case, bytes) in [
        ("text32", 32),
        ("text64", 64),
        ("text128", 128),
        ("text256", 256),
    ] {
        let value = std::str::from_utf8(&TEXT[..bytes - PREFIX.len() - 1]).unwrap();
        compare(
            reader,
            case,
            value,
            value,
            |value| unsafe {
                libc::syslog(
                    PRIORITY,
                    c"[INFO probe] %.*s\n".as_ptr(),
                    value.len() as libc::c_int,
                    value.as_ptr().cast::<libc::c_char>(),
                );
            },
            |value| log::info!(target: "probe", "{value}"),
        );
    }
    compare(
        reader,
        "i32",
        -123_456_789i32,
        "value=-123456789",
        |value| unsafe {
            libc::syslog(PRIORITY, c"[INFO probe] value=%d\n".as_ptr(), value);
        },
        |value| log::info!(target: "probe", "value={value}"),
    );
    compare(
        reader,
        "u32",
        4_000_000_000u32,
        "value=4000000000",
        |value| unsafe {
            libc::syslog(PRIORITY, c"[INFO probe] value=%u\n".as_ptr(), value);
        },
        |value| log::info!(target: "probe", "value={value}"),
    );
    compare(
        reader,
        "i64",
        -1_234_567_890_123_456_789i64,
        "value=-1234567890123456789",
        |value| unsafe {
            libc::syslog(
                PRIORITY,
                c"[INFO probe] value=%lld\n".as_ptr(),
                value as libc::c_longlong,
            );
        },
        |value| log::info!(target: "probe", "value={value}"),
    );
    compare(
        reader,
        "u64",
        u64::MAX,
        "value=18446744073709551615",
        |value| unsafe {
            libc::syslog(
                PRIORITY,
                c"[INFO probe] value=%llu\n".as_ptr(),
                value as libc::c_ulonglong,
            );
        },
        |value| log::info!(target: "probe", "value={value}"),
    );
    compare(
        reader,
        "hex32",
        0x01ab_cdefu32,
        "value=0x01abcdef",
        |value| unsafe {
            libc::syslog(PRIORITY, c"[INFO probe] value=0x%08x\n".as_ptr(), value);
        },
        |value| log::info!(target: "probe", "value=0x{value:08x}"),
    );
    compare(
        reader,
        "f32",
        -12.375f32,
        "value=-12.375",
        |value| unsafe {
            // C varargs promote float to double.
            libc::syslog(
                PRIORITY,
                c"[INFO probe] value=%.3f\n".as_ptr(),
                f64::from(value),
            );
        },
        |value| log::info!(target: "probe", "value={value:.3}"),
    );
    compare(
        reader,
        "f64",
        37.1259765625f64,
        "value=37.1259766",
        |value| unsafe {
            libc::syslog(PRIORITY, c"[INFO probe] value=%.7f\n".as_ptr(), value);
        },
        |value| log::info!(target: "probe", "value={value:.7}"),
    );
    compare(
        reader,
        "imu",
        (123456789u64, [0.125f32, -1.25, 9.875, 0.5, -0.625, 0.0]),
        "t_us=123456789 imu=[0.125,-1.250,9.875,0.500,-0.625,0.000]",
        |(time, [ax, ay, az, gx, gy, gz])| unsafe {
            libc::syslog(
                PRIORITY,
                c"[INFO probe] t_us=%llu imu=[%.3f,%.3f,%.3f,%.3f,%.3f,%.3f]\n".as_ptr(),
                time as libc::c_ulonglong,
                f64::from(ax),
                f64::from(ay),
                f64::from(az),
                f64::from(gx),
                f64::from(gy),
                f64::from(gz),
            );
        },
        |(time, [ax, ay, az, gx, gy, gz])| log::info!(target: "probe", "t_us={time} imu=[{ax:.3},{ay:.3},{az:.3},{gx:.3},{gy:.3},{gz:.3}]"),
    );
    compare(
        reader,
        "gnss",
        (37.1259765625f64, -122.875f64, 15.375f64),
        "lat=37.1259766 lon=-122.8750000 alt=15.38",
        |(lat, lon, alt)| unsafe {
            libc::syslog(
                PRIORITY,
                c"[INFO probe] lat=%.7f lon=%.7f alt=%.2f\n".as_ptr(),
                lat,
                lon,
                alt,
            );
        },
        |(lat, lon, alt)| log::info!(target: "probe", "lat={lat:.7} lon={lon:.7} alt={alt:.2}"),
    );
    compare_fixed(reader, "f32", -12.375f32, "value=-12.375", |value| {
        log::info!(target: "probe", "value={:.3}", FixedDecimal(f64::from(value)));
    });
    compare_fixed(
        reader,
        "f64",
        37.1259765625f64,
        "value=37.1259766",
        |value| {
            log::info!(target: "probe", "value={:.7}", FixedDecimal(value));
        },
    );
    compare_fixed(
        reader,
        "imu",
        (123456789u64, [0.125f32, -1.25, 9.875, 0.5, -0.625, 0.0]),
        "t_us=123456789 imu=[0.125,-1.250,9.875,0.500,-0.625,0.000]",
        |(time, values)| {
            let [ax, ay, az, gx, gy, gz] = values.map(|value| FixedDecimal(f64::from(value)));
            log::info!(target: "probe", "t_us={time} imu=[{ax:.3},{ay:.3},{az:.3},{gx:.3},{gy:.3},{gz:.3}]");
        },
    );
    compare_fixed(
        reader,
        "gnss",
        (37.1259765625f64, -122.875f64, 15.375f64),
        "lat=37.1259766 lon=-122.8750000 alt=15.38",
        |(lat, lon, alt)| {
            log::info!(target: "probe", "lat={:.7} lon={:.7} alt={:.2}", FixedDecimal(lat), FixedDecimal(lon), FixedDecimal(alt));
        },
    );
}
