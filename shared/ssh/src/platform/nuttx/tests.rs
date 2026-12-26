//! Exercise the managed Rust child lifecycle against controllable native results.
#![allow(unsafe_code)]
use super::*;
use std::{
    ffi::c_char,
    sync::atomic::{AtomicBool, AtomicI32, Ordering::SeqCst},
};

static REAP: AtomicI32 = AtomicI32::new(0);
static READY: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);
static PID: AtomicI32 = AtomicI32::new(100);

#[no_mangle]
extern "C" fn maintenance_spawn() -> i32 {
    REAP.store(0, SeqCst);
    READY.store(false, SeqCst);
    CANCEL.store(false, SeqCst);
    PID.fetch_add(1, SeqCst) + 1
}
#[no_mangle]
extern "C" fn maintenance_reaped(pid: i32) -> i32 {
    assert_eq!(pid, PID.load(SeqCst));
    REAP.load(SeqCst)
}
#[no_mangle]
extern "C" fn dropbear_service_ready(pid: i32) -> bool {
    assert_eq!(pid, PID.load(SeqCst));
    READY.load(SeqCst)
}
#[no_mangle]
extern "C" fn dropbear_service_cancel_owner(pid: i32) {
    assert_eq!(pid, PID.load(SeqCst));
    CANCEL.store(true, SeqCst);
}
#[no_mangle]
extern "C" fn dropbear_service_forget_owner(pid: i32) {
    assert_eq!(pid, PID.load(SeqCst));
    CANCEL.store(false, SeqCst);
}
#[no_mangle]
extern "C" fn maintenance_hostkey() -> *const c_char {
    concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml\0")
        .as_ptr()
        .cast()
}
#[no_mangle]
extern "C" fn maintenance_passwd() -> *const c_char {
    maintenance_hostkey()
}
#[no_mangle]
extern "C" fn maintenance_bind_address() -> *const c_char {
    c"127.0.0.1".as_ptr()
}

#[test]
fn readiness_reap_error_and_late_retirement_keep_child_admission() {
    let mut session = start().unwrap().unwrap();
    assert_eq!(
        session.wait_ready_until(Instant::now()).unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    assert!(!session.is_retired());
    assert_eq!(
        session.stop_until(Instant::now()).unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
    assert!(CANCEL.load(SeqCst));
    assert!(matches!(start(), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
    // Reap failures must never turn into success (or a retry loop in Drop).
    REAP.store(-5, SeqCst);
    assert_eq!(
        session
            .stop_until(Instant::now())
            .unwrap_err()
            .raw_os_error(),
        Some(5)
    );
    drop(session);
    assert!(start().is_err());
    REAP.store(1, SeqCst);
    let mut session = start().unwrap().unwrap();
    READY.store(true, SeqCst);
    session.wait_ready().unwrap();
    REAP.store(1, SeqCst);
    session.stop().unwrap();
    assert!(session.is_retired());
    assert!(!CANCEL.load(SeqCst));
    let mut failed = start().unwrap().unwrap();
    REAP.store(2, SeqCst);
    assert_eq!(
        failed.wait_ready().unwrap_err().kind(),
        io::ErrorKind::ConnectionAborted
    );
    assert!(failed.is_retired());
    assert_eq!(
        failed.stop().unwrap_err().kind(),
        io::ErrorKind::ConnectionAborted
    );
    let mut reopened = start().unwrap().unwrap();
    REAP.store(1, SeqCst);
    reopened.stop().unwrap();
}
