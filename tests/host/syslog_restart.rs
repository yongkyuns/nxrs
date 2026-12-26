//! Real application installation, real log facade, and actual native provider.
//! Only syslog_write is substituted. Fresh processes isolate global log state.
#![allow(dead_code)]

extern crate self as logging;
pub use logging_facade::{Line, install, wire};
pub mod system_log {
    pub use crate::{Reader, Sink, open, sink};
}

use std::{
    alloc::System,
    io,
    sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    },
};

include!(env!("SYSLOG_TEST_LIMITS"));
#[path = "../allocation-probe/src/lib.rs"]
mod allocation_probe;
#[path = "../../app/motion-tracker/src/diagnostics.rs"]
mod diagnostics;
mod syslog {
    pub use crate::{MAX_READ_LEN, MAX_WRITE_LEN};
}
// Host fixture supplies the NuttX libc extension's exact raw symbol.
extern crate self as libc;
pub const EINVAL: i32 = 22;
pub const EIO: i32 = 5;
unsafe extern "C" {
    pub fn syslog_write(bytes: *const std::ffi::c_char, len: usize) -> isize;
}
#[path = "../../os/src/platform/nuttx/syslog.rs"]
mod provider;
pub use provider::{Reader, Sink, open, sink};

#[global_allocator]
static ALLOCATOR: allocation_probe::Tracking<System> = allocation_probe::Tracking::new(System);
static FOREIGN_CALLS: AtomicUsize = AtomicUsize::new(0);
static WRITE_ENTERED: Barrier = Barrier::new(2);
static WRITE_RELEASED: Barrier = Barrier::new(2);

unsafe extern "C" {
    fn test_reset();
    fn test_set_before_first_write(hook: Option<unsafe extern "C" fn()>);
    static mut test_calls: i32;
    static mut test_len: usize;
    static mut test_bytes: [u8; 512];
}

fn assert_native(calls: i32, bytes: &[u8]) {
    let (actual_calls, actual_len, actual_bytes) = unsafe { (test_calls, test_len, test_bytes) };
    assert_eq!(actual_calls, calls);
    assert_eq!(&actual_bytes[..actual_len], bytes);
}

fn own() {
    unsafe { test_reset() };
    // The callback must remain valid after its installing thread has exited.
    std::thread::spawn(diagnostics::install)
        .join()
        .unwrap()
        .unwrap();
    assert_native(1, b"syslog: RAM log online\n");
    unsafe { test_reset() };
    log::info!(target: "restart-control", "generation {}", 0);
    assert_native(1, b"[INFO restart-control] generation 0\n");

    for (generation, expected) in [
        (1, b"[INFO restart-control] generation 1\n"),
        (2, b"[INFO restart-control] generation 2\n"),
    ] {
        unsafe { test_reset() };
        let before = ALLOCATOR.snapshot();
        let installed = diagnostics::install();
        ALLOCATOR
            .snapshot()
            .no_allocator_calls_since(before)
            .unwrap();
        installed.unwrap();
        assert_native(0, b"");
        log::info!(target: "restart-control", "generation {}", generation);
        assert_native(1, expected);
    }

    let before = ALLOCATOR.snapshot();
    let allocated = Box::new([7u8; 32]);
    std::hint::black_box(&allocated);
    assert!(
        ALLOCATOR
            .snapshot()
            .no_allocator_calls_since(before)
            .is_err()
    );
    drop(allocated);
    println!(
        "syslog_restart own PASS cold=1 repeated=2 repeated_zero_call_windows=2 allocator_positive_control=1"
    );
}

unsafe extern "C" fn pause_first_native_write() {
    WRITE_ENTERED.wait();
    WRITE_RELEASED.wait();
}

fn busy() {
    unsafe {
        test_reset();
        test_set_before_first_write(Some(pause_first_native_write));
    }
    let first = std::thread::spawn(diagnostics::install);
    WRITE_ENTERED.wait();
    // Native setup is paused deterministically, before log::set_boxed_logger.
    // A second own installer must return without entering the native call.
    let second = diagnostics::install();
    WRITE_RELEASED.wait();
    let first = first.join().unwrap();
    unsafe { test_set_before_first_write(None) };
    assert_eq!(second.unwrap_err().kind(), io::ErrorKind::WouldBlock);
    first.unwrap();
    assert_native(1, b"syslog: RAM log online\n");
    unsafe { test_reset() };
    diagnostics::install().unwrap();
    log::info!(target: "restart-control", "owner survived");
    assert_native(1, b"[INFO restart-control] owner survived\n");
    println!("syslog_restart busy PASS blocked_native_setup=1 rejected_overlap=1 owner_survived=1");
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
    log::set_max_level(log::LevelFilter::Info);
    for _ in 0..2 {
        unsafe { test_reset() };
        let error = diagnostics::install().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(FOREIGN_CALLS.load(Ordering::Relaxed), 0);
        assert_native(2, b"syslog: tracker logger already installed\n");
    }
    unsafe { test_reset() };
    log::info!(target: "restart-control", "foreign owner retained");
    assert_eq!(FOREIGN_CALLS.load(Ordering::Relaxed), 1);
    assert_native(0, b"");
    println!(
        "syslog_restart foreign PASS refusals=2 callbacks_during_refusal=0 foreign_owner_retained=1"
    );
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("own") => own(),
        Some("busy") => busy(),
        Some("foreign") => foreign(),
        _ => panic!("expected own, busy or foreign"),
    }
}
