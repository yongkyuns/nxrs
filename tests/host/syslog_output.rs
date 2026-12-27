//! Actual common publisher and RAMLOG reader with the native syslog symbol replaced.
#![allow(dead_code)]
use log::LevelFilter;
use std::{
    alloc::System,
    fs,
    io::{self, Read},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Barrier,
    },
};
use syslog::{Priority, MAX_READ_LEN, MAX_WRITE_LEN};
#[path = "../allocation-probe/src/lib.rs"]
mod allocation_probe;
extern crate self as libc;
extern crate self as os;
#[allow(non_camel_case_types)]
pub type c_char = std::ffi::c_char;
#[allow(non_camel_case_types)]
pub type c_int = std::ffi::c_int;
pub const EINVAL: i32 = 22;
pub const LOG_USER: i32 = 8;
pub const LOG_ERR: i32 = 3;
pub const LOG_WARNING: i32 = 4;
pub const LOG_INFO: i32 = 6;
pub const LOG_DEBUG: i32 = 7;
unsafe extern "C" {
    #[link_name = "test_syslog"]
    pub fn syslog(priority: c_int, format: *const c_char, ...);
    fn test_reset();
    fn test_set_before_first_write(hook: Option<unsafe extern "C" fn()>);
    static test_calls: i32;
    static test_priority: i32;
    static test_len: usize;
    static test_bytes: [u8; 512];
}
#[path = "../../os/src/platform/nuttx/syslog.rs"]
pub(crate) mod provider;
#[path = "../../os/src/platform/unbound/syslog.rs"]
mod unbound;
#[path = "../../os/src/unix_syslog.rs"]
mod unix_syslog;
mod platform {
    pub(crate) use crate::provider as syslog;
}
#[path = "../../service/logging/src/facade.rs"]
mod facade;
#[path = "../../os/src/syslog.rs"]
mod syslog;

#[global_allocator]
static ALLOCATOR: allocation_probe::Tracking<System> = allocation_probe::Tracking::new(System);
static WINDOWS: AtomicUsize = AtomicUsize::new(0);
static FOREIGN_CALLS: AtomicUsize = AtomicUsize::new(0);
static WRITE_ENTERED: Barrier = Barrier::new(2);
static WRITE_RELEASED: Barrier = Barrier::new(2);

fn no_alloc<T>(operation: impl FnOnce() -> T) -> T {
    let before = ALLOCATOR.snapshot();
    let result = operation();
    ALLOCATOR
        .snapshot()
        .no_allocator_calls_since(before)
        .unwrap();
    WINDOWS.fetch_add(1, Ordering::Relaxed);
    result
}

fn assert_native(calls: i32, priority: i32, bytes: &[u8]) {
    let (actual_calls, actual_priority, len, data) =
        unsafe { (test_calls, test_priority, test_len, test_bytes) };
    assert_eq!(actual_calls, calls);
    if calls > 0 {
        assert_eq!(actual_priority, LOG_USER | priority);
    }
    assert_eq!(&data[..len], bytes);
}

fn provider_checks() {
    assert_eq!(MAX_WRITE_LEN, 256);
    assert_eq!(MAX_READ_LEN, 96);
    assert_eq!(
        unbound::prepare().unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(
        unbound::open().unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    if env!("SYSLOG_TEST_VALID") != "True" {
        assert_eq!(
            no_alloc(provider::prepare).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            no_alloc(syslog::open).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_native(0, 0, b"");
        return;
    }
    no_alloc(provider::prepare).unwrap();
    assert_native(1, LOG_INFO, b"syslog: RAM log online\n");
    for (level, priority) in [
        (Priority::Error, LOG_ERR),
        (Priority::Warning, LOG_WARNING),
        (Priority::Info, LOG_INFO),
        (Priority::Debug, LOG_DEBUG),
    ] {
        unsafe { test_reset() };
        no_alloc(|| provider::write(level, b"literal %n %s UTF-8 \xc3\xa9\n")).unwrap();
        assert_native(1, priority, b"literal %n %s UTF-8 \xc3\xa9\n");
    }
    unsafe { test_reset() };
    no_alloc(|| provider::write(Priority::Info, &[b'x'; MAX_WRITE_LEN])).unwrap();
    assert_native(1, LOG_INFO, &[b'x'; MAX_WRITE_LEN]);
    for bytes in [&[b'x'; MAX_WRITE_LEN + 1][..], b"embedded\0NUL"] {
        assert_eq!(
            no_alloc(|| provider::write(Priority::Info, bytes))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_native(1, LOG_INFO, &[b'x'; MAX_WRITE_LEN]);
    }
    let mut reader: syslog::Reader = syslog::open().unwrap();
    assert_eq!(
        no_alloc(syslog::open).unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    let mut buffer = [0xa5; 256];
    assert_eq!(no_alloc(|| reader.read(&mut buffer)).unwrap(), MAX_READ_LEN);
    assert_eq!(
        &buffer[..MAX_READ_LEN],
        &(0..MAX_READ_LEN as u8).collect::<Vec<_>>()
    );
    assert!(buffer[MAX_READ_LEN..].iter().all(|byte| *byte == 0xa5));
    assert_eq!(no_alloc(|| reader.read(&mut [])).unwrap(), 0);
    assert_eq!(no_alloc(|| reader.read(&mut buffer)).unwrap(), MAX_READ_LEN);
    for (index, byte) in buffer[..MAX_READ_LEN].iter().enumerate() {
        assert_eq!(*byte, (MAX_READ_LEN + index) as u8);
    }
    assert_eq!(no_alloc(|| reader.read(&mut buffer)).unwrap(), 64);
    for (index, byte) in buffer[..64].iter().enumerate() {
        assert_eq!(*byte, (192 + index) as u8);
    }
    assert_eq!(
        no_alloc(|| reader.read(&mut buffer)).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    drop(reader);
    drop(syslog::open().unwrap());

    let path = env!("SYSLOG_TEST_FILE");
    fs::remove_file(path).unwrap();
    assert_eq!(
        syslog::open().unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    fs::write(path, b"reopened").unwrap();
    let mut reader: syslog::Reader = syslog::open().unwrap();
    assert_eq!(no_alloc(|| reader.read(&mut buffer)).unwrap(), 8);
    assert_eq!(&buffer[..8], b"reopened");
}

fn own() {
    std::thread::spawn(|| no_alloc(|| facade::init(LevelFilter::Info)))
        .join()
        .unwrap()
        .unwrap();
    assert_native(1, LOG_INFO, b"syslog: RAM log online\n");
    for generation in 0..3 {
        unsafe { test_reset() };
        no_alloc(|| facade::init(LevelFilter::Info)).unwrap();
        assert_native(0, 0, b"");
        no_alloc(|| log::warn!(target: "restart-control", "generation {}", generation));
        assert_native(
            1,
            LOG_WARNING,
            format!("[WARN restart-control] generation {generation}\n").as_bytes(),
        );
    }
    unsafe { test_reset() };
    log::debug!("filtered");
    assert_native(0, 0, b"");
    facade::init(LevelFilter::Debug).unwrap();
    log::debug!(target: "filter", "enabled");
    assert_native(1, LOG_DEBUG, b"[DEBUG filter] enabled\n");
    unsafe { test_reset() };
    let value = std::hint::black_box(-12.375f32);
    let position = std::hint::black_box(37.1259765625f64);
    let count = std::hint::black_box(u64::MAX);
    no_alloc(|| log::info!(target: "numeric", "f32={value:.3} f64={position:.7} count={count}"));
    assert_native(1, LOG_INFO, b"[INFO numeric] f32=-12.375 f64=37.1259766 count=18446744073709551615\n");
}
unsafe extern "C" fn pause_first_native_write() {
    WRITE_ENTERED.wait();
    WRITE_RELEASED.wait();
}
fn busy() {
    unsafe {
        test_set_before_first_write(Some(pause_first_native_write));
    }
    let first = std::thread::spawn(|| facade::init(LevelFilter::Info));
    WRITE_ENTERED.wait();
    let second = facade::init(LevelFilter::Info);
    WRITE_RELEASED.wait();
    first.join().unwrap().unwrap();
    assert_eq!(second.unwrap_err().kind(), io::ErrorKind::WouldBlock);
    unsafe { test_reset() };
    facade::init(LevelFilter::Info).unwrap();
    log::info!(target: "restart-control", "owner survived");
    assert_native(1, LOG_INFO, b"[INFO restart-control] owner survived\n");
}
struct Foreign;
impl log::Log for Foreign {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, _: &log::Record<'_>) {
        FOREIGN_CALLS.fetch_add(1, Ordering::Relaxed);
    }
    fn flush(&self) {}
}
fn foreign() {
    log::set_logger(&Foreign).unwrap();
    log::set_max_level(LevelFilter::Info);
    for _ in 0..2 {
        unsafe { test_reset() };
        assert_eq!(
            facade::init(LevelFilter::Info).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(FOREIGN_CALLS.load(Ordering::Relaxed), 0);
        assert_native(2, LOG_ERR, b"syslog: logger already installed\n");
    }
    log::info!("foreign retained");
    assert_eq!(FOREIGN_CALLS.load(Ordering::Relaxed), 1);
}
fn main() {
    let case = std::env::args().nth(1).unwrap();
    match case.as_str() {
        "provider" => provider_checks(),
        "own" => own(),
        "busy" => busy(),
        "foreign" => foreign(),
        _ => panic!("unknown fixture"),
    }
    let before = ALLOCATOR.snapshot();
    let allocated = Box::new([7u8; 32]);
    std::hint::black_box(&allocated);
    assert!(ALLOCATOR
        .snapshot()
        .no_allocator_calls_since(before)
        .is_err());
    println!(
        "syslog {case} PASS zero_call_windows={} allocator_positive_control=1",
        WINDOWS.load(Ordering::Relaxed)
    );
}
