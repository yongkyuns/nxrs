//! Exercise the actual NuttX peripheral owner with a controlled native stop.
//! Native Bluetooth ABI and timing are qualified separately on NuttX.
#![cfg(feature = "peripheral")]

use ble::{peripheral, Error, Uuid};
use peripheral::{Service, Wake};
use std::ffi::{c_uint, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::thread;
use std::time::Duration;

#[path = "../src/platform/nuttx/peripheral.rs"]
mod nuttx_peripheral;

static STOP: Mutex<(bool, bool)> = Mutex::new((false, false));
static STOP_CHANGED: Condvar = Condvar::new();
static ADVERTISING: AtomicBool = AtomicBool::new(false);
static FAIL_START: AtomicBool = AtomicBool::new(false);

#[no_mangle]
static peripheral_max_connections: c_uint = 1;

#[no_mangle]
extern "C" fn bt_conn_admission_pending() -> bool {
    false
}

#[no_mangle]
extern "C" fn peripheral_register(_: *const u8, _: bool) {}

#[no_mangle]
extern "C" fn peripheral_start() -> i32 {
    if FAIL_START.swap(false, Ordering::AcqRel) {
        return -1;
    }
    if ADVERTISING.swap(true, Ordering::AcqRel) {
        return -1;
    }
    0
}

#[no_mangle]
extern "C" fn peripheral_stop() {
    let mut stop = STOP.lock().unwrap();
    stop.0 = true;
    STOP_CHANGED.notify_all();
    while !stop.1 {
        stop = STOP_CHANGED.wait(stop).unwrap();
    }
    assert!(ADVERTISING.swap(false, Ordering::AcqRel));
}

#[no_mangle]
extern "C" fn bt_conn_lookup_handle(_: u16) -> *mut c_void {
    std::ptr::null_mut()
}

#[no_mangle]
extern "C" fn bt_conn_release(_: *mut c_void) {}
#[no_mangle]
extern "C" fn peripheral_disconnect(_: *mut c_void) {}

fn open() -> Result<impl peripheral::Listener, Error> {
    nuttx_peripheral::open_peripheral(
        Service {
            uuid: Uuid([1; 16]),
            ingress: Uuid([2; 16]),
            egress: Uuid([3; 16]),
        },
        None,
        Wake::Thread(thread::current()),
    )
}

#[test]
fn failed_start_and_concurrent_retirement_release_the_listener_safely() {
    FAIL_START.store(true, Ordering::Release);
    assert!(matches!(open(), Err(Error::Io)));
    let listener = open().unwrap();
    thread::scope(|scope| {
        let retiring = scope.spawn(move || drop(listener));
        let stop = STOP.lock().unwrap();
        let (mut stop, result) = STOP_CHANGED
            .wait_timeout_while(stop, Duration::from_secs(2), |stop| !stop.0)
            .unwrap();
        let entered = !result.timed_out();
        let busy = entered && matches!(open(), Err(Error::Busy));
        // Always release the native stop before asserting the result.
        stop.1 = true;
        STOP_CHANGED.notify_all();
        drop(stop);
        retiring.join().unwrap();
        assert!(entered);
        assert!(busy);
    });
    assert!(!ADVERTISING.load(Ordering::Acquire));
    let listener = open().unwrap();
    assert!(ADVERTISING.load(Ordering::Acquire));
    drop(listener);
    assert!(!ADVERTISING.load(Ordering::Acquire));
}
