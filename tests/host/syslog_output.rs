//! Actual provider and ABI adapter; only the native syslog_write is replaced.
//! Ordinary files exercise Read mechanics, not NuttX ring semantics or ABI.
#![allow(dead_code)]

use std::{alloc::System, fs, io::Read, sync::atomic::AtomicUsize};
include!(env!("SYSLOG_TEST_LIMITS"));

#[path = "../allocation-probe/src/lib.rs"]
mod allocation_probe;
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
#[path = "../../os/src/platform/unbound/syslog.rs"]
mod unbound;

#[global_allocator]
static ALLOCATOR: allocation_probe::Tracking<System> = allocation_probe::Tracking::new(System);
static WINDOWS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" {
    fn test_reset();
    static test_calls: i32;
    static test_len: usize;
    static test_bytes: [u8; 512];
    static mut test_error: i32;
    static mut test_short: i32;
}

fn zero_calls<T>(operation: impl FnOnce() -> T) -> T {
    let before = ALLOCATOR.snapshot();
    let result = operation();
    ALLOCATOR
        .snapshot()
        .no_allocator_calls_since(before)
        .unwrap();
    WINDOWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    result
}

fn main() {
    assert_eq!(MAX_WRITE_LEN, 256);
    assert_eq!(MAX_READ_LEN, 96);
    assert_eq!(
        unbound::sink().unwrap_err().kind(),
        std::io::ErrorKind::Unsupported
    );
    assert_eq!(
        unbound::open().unwrap_err().kind(),
        std::io::ErrorKind::Unsupported
    );

    if env!("SYSLOG_TEST_VALID") == "True" {
        qualified_provider();
    } else {
        assert_eq!(
            zero_calls(provider::sink).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
        assert_eq!(
            zero_calls(provider::open).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
        assert_eq!(unsafe { test_calls }, 0);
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
        "syslog_provider valid={} zero_call_windows={} allocator_positive_control=1",
        env!("SYSLOG_TEST_VALID"),
        WINDOWS.load(std::sync::atomic::Ordering::Relaxed)
    );
}

fn qualified_provider() {
    unsafe { test_reset() };
    let sink = zero_calls(provider::sink).unwrap();
    assert_eq!(unsafe { test_calls }, 1);
    assert_eq!(unsafe { test_len }, b"syslog: RAM log online\n".len());
    assert_eq!(
        &unsafe { test_bytes }[..unsafe { test_len }],
        b"syslog: RAM log online\n"
    );
    let copied = sink;
    let bytes = [0x57; MAX_WRITE_LEN];
    unsafe { test_reset() };
    zero_calls(|| copied.write(&bytes)).unwrap();
    assert_eq!(unsafe { test_calls }, 1);
    assert_eq!(unsafe { test_len }, MAX_WRITE_LEN);
    assert_eq!(&unsafe { test_bytes }[..MAX_WRITE_LEN], &bytes);

    let before_calls = unsafe { test_calls };
    assert_eq!(
        zero_calls(|| sink.write(&[0; MAX_WRITE_LEN + 1]))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::InvalidInput
    );
    assert_eq!(unsafe { test_calls }, before_calls);
    zero_calls(|| sink.write(b"%n\0\xff\n")).unwrap();
    assert_eq!(&unsafe { test_bytes }[..5], b"%n\0\xff\n");
    assert_eq!(unsafe { test_len }, 5);
    assert_eq!(unsafe { test_calls }, before_calls + 1);

    for error in [4, 5, 12, env!("SYSLOG_TEST_EAGAIN").parse().unwrap()] {
        unsafe {
            test_reset();
            test_error = error;
        }
        assert_eq!(
            zero_calls(|| sink.write(b"fault\n"))
                .unwrap_err()
                .raw_os_error(),
            Some(error)
        );
        assert_eq!(unsafe { test_calls }, 1);
    }
    unsafe {
        test_reset();
        test_short = 1;
    }
    assert_eq!(
        zero_calls(|| sink.write(b"partial\n")).unwrap_err().kind(),
        std::io::ErrorKind::WriteZero
    );
    assert_eq!(unsafe { test_calls }, 1);
    unsafe {
        test_reset();
        test_error = 5;
    }
    assert_eq!(
        zero_calls(provider::sink).unwrap_err().raw_os_error(),
        Some(5)
    );
    assert_eq!(unsafe { test_calls }, 1);
    unsafe { test_reset() };

    let mut reader = provider::open().unwrap();
    assert_eq!(
        zero_calls(provider::open).unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    let mut buffer = [0xa5; 256];
    assert_eq!(
        zero_calls(|| reader.read(&mut buffer)).unwrap(),
        MAX_READ_LEN
    );
    assert_eq!(
        &buffer[..MAX_READ_LEN],
        &(0..MAX_READ_LEN as u8).collect::<Vec<_>>()
    );
    assert!(buffer[MAX_READ_LEN..].iter().all(|byte| *byte == 0xa5));
    assert_eq!(zero_calls(|| reader.read(&mut [])).unwrap(), 0);
    assert_eq!(
        zero_calls(|| reader.read(&mut buffer)).unwrap(),
        MAX_READ_LEN
    );
    for (index, byte) in buffer[..MAX_READ_LEN].iter().enumerate() {
        assert_eq!(*byte, (MAX_READ_LEN + index) as u8);
    }
    assert_eq!(zero_calls(|| reader.read(&mut buffer)).unwrap(), 64);
    for (index, byte) in buffer[..64].iter().enumerate() {
        assert_eq!(*byte, (192 + index) as u8);
    }
    assert_eq!(
        zero_calls(|| reader.read(&mut buffer)).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    drop(reader);
    drop(provider::open().unwrap());

    let path = env!("SYSLOG_TEST_FILE");
    fs::remove_file(path).unwrap();
    assert_eq!(
        provider::open().unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    fs::write(path, b"reopened").unwrap();
    let mut reader = provider::open().unwrap();
    assert_eq!(zero_calls(|| reader.read(&mut buffer)).unwrap(), 8);
    assert_eq!(&buffer[..8], b"reopened");
}
