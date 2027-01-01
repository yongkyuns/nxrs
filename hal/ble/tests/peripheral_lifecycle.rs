//! Exercise the actual NuttX peripheral owner with a controlled native stop.
//! Native Bluetooth ABI and timing are qualified separately on NuttX.
#![cfg(feature = "peripheral")]

use ble::{peripheral, Error, Uuid};
use peripheral::{Listener, Service, Wake};
use std::ffi::{c_uint, c_void};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[path = "../src/platform/nuttx/peripheral.rs"]
mod nuttx_peripheral;

static STOP: Mutex<(bool, bool)> = Mutex::new((false, false));
static STOP_CHANGED: Condvar = Condvar::new();
static ADVERTISING: AtomicBool = AtomicBool::new(false);
static FAIL_START: AtomicBool = AtomicBool::new(false);
static FAIL_STOP: AtomicBool = AtomicBool::new(false);
static CONNECTED: AtomicBool = AtomicBool::new(false);
static NOTIFIED: AtomicBool = AtomicBool::new(false);

unsafe extern "C" {
    fn peripheral_connection_rust(connected: bool, handle: u16);
    fn peripheral_notify_rust(enabled: bool);
    fn peripheral_read_rust(destination: *mut u8, count: u8) -> i32;
    fn peripheral_write_rust(source: *const u8, count: u8, framed: bool) -> i32;
}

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
extern "C" fn peripheral_stop() -> i32 {
    if FAIL_STOP.swap(false, Ordering::AcqRel) {
        return -1;
    }
    let mut stop = STOP.lock().unwrap();
    stop.0 = true;
    STOP_CHANGED.notify_all();
    while !stop.1 {
        stop = STOP_CHANGED.wait(stop).unwrap();
    }
    ADVERTISING.store(false, Ordering::Release);
    0
}

#[no_mangle]
extern "C" fn bt_conn_lookup_handle(handle: u16) -> *mut c_void {
    if CONNECTED.load(Ordering::Acquire) && handle == 1 {
        std::ptr::from_ref(&CONNECTED).cast_mut().cast()
    } else {
        std::ptr::null_mut()
    }
}

#[no_mangle]
extern "C" fn bt_conn_release(_: *mut c_void) {}
#[no_mangle]
extern "C" fn peripheral_disconnect(_: *mut c_void) {
    assert!(CONNECTED.swap(false, Ordering::AcqRel));
    unsafe { peripheral_connection_rust(false, 1) };
}

#[no_mangle]
unsafe extern "C" fn peripheral_notify(
    _: *mut c_void,
    data: *const u8,
    count: usize,
    blocked: *mut u8,
) -> i32 {
    let data = unsafe { std::slice::from_raw_parts(data, count) };
    assert_eq!(data[..4], [0; 4]);
    assert_eq!(data[4..], [7; 40]);
    assert!(!NOTIFIED.swap(true, Ordering::AcqRel));
    unsafe { *blocked = 0 };
    count as i32
}

#[no_mangle]
extern "C" fn bt_att_notify_capacity(_: *mut c_void) -> usize {
    244
}

#[no_mangle]
extern "C" fn peripheral_transmit_idle(_: *mut c_void) -> bool {
    true
}

#[cfg(feature = "probe")]
#[no_mangle]
unsafe extern "C" fn peripheral_pressure(_: *mut c_void, values: *mut i32) {
    unsafe { std::ptr::write_bytes(values, 0, 5) };
}

#[no_mangle]
extern "C" fn peripheral_interval(_: *mut c_void) -> u16 {
    12
}

#[no_mangle]
extern "C" fn peripheral_request_interval(_: *mut c_void, _: u16, _: u16, _: u16, _: u16) -> i32 {
    0
}

fn open() -> Result<impl peripheral::Listener, Error> {
    nuttx_peripheral::open_peripheral(
        Service {
            uuid: Uuid([1; 16]),
            ingress: Uuid([2; 16]),
            egress: Uuid([3; 16]),
        },
        Some(Service {
            uuid: Uuid([4; 16]),
            ingress: Uuid([5; 16]),
            egress: Uuid([6; 16]),
        }),
        Wake::Thread(thread::current()),
    )
}

#[test]
fn listener_retirement_and_transport_mode_preserve_connection_lifetimes() {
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

    transport_mode_is_fixed_for_each_connection();

    // A failed explicit shutdown retains the native owner. Once retired, the
    // old listener cannot consume a new owner's connection or readiness.
    let mut listener = open().unwrap();
    let mut old_transport = connect(&mut listener);
    FAIL_STOP.store(true, Ordering::Release);
    assert_eq!(
        listener.shutdown(Instant::now() + Duration::from_secs(1)),
        Err(Error::Io)
    );
    assert!(matches!(open(), Err(Error::Busy)));
    assert!(CONNECTED.load(Ordering::Acquire));
    listener
        .shutdown(Instant::now() + Duration::from_secs(1))
        .unwrap();
    assert!(!CONNECTED.load(Ordering::Acquire));
    assert!(old_transport.write(&[1]).is_err());
    let mut replacement = open().unwrap();
    let _transport = connect(&mut replacement);
    assert!(matches!(listener.accept(), Err(Error::Unavailable)));
    assert!(!listener.take_ready());
    assert!(listener.service().is_err());
    drop(listener);
    assert!(CONNECTED.load(Ordering::Acquire));
}

fn connect<L: Listener>(listener: &mut L) -> L::Transport {
    assert!(ADVERTISING.swap(false, Ordering::AcqRel));
    assert!(!CONNECTED.swap(true, Ordering::AcqRel));
    unsafe { peripheral_connection_rust(true, 1) };
    listener.accept().unwrap().unwrap()
}

fn transport_mode_is_fixed_for_each_connection() {
    let mut listener = open().unwrap();
    let mut transport = connect(&mut listener);
    let mut bytes = [0; 20];
    // Empty probing and initial CCC configuration must allow notifications.
    assert!(!listener.notifying());
    unsafe { peripheral_notify_rust(false) };
    assert_eq!(unsafe { peripheral_read_rust(bytes.as_mut_ptr(), 20) }, 0);
    unsafe { peripheral_notify_rust(true) };
    unsafe { peripheral_notify_rust(true) };
    assert!(listener.notifying());
    let ingress = [0, 1, 2];
    assert_eq!(
        unsafe { peripheral_write_rust(ingress.as_ptr(), 3, false) },
        -1
    );
    assert_eq!(
        unsafe { peripheral_write_rust(ingress.as_ptr(), 3, true) },
        3
    );
    transport.read_exact(&mut bytes[..2]).unwrap();
    assert_eq!(bytes[..2], [1, 2]);
    let outgoing = [7; 40];
    transport.write_all(&outgoing).unwrap();
    listener.service().unwrap();
    assert!(NOTIFIED.load(Ordering::Acquire));
    let partial_ack = [1, 20, 0, 0, 0];
    assert_eq!(
        unsafe { peripheral_write_rust(partial_ack.as_ptr(), 5, true) },
        5
    );
    listener.service().unwrap();
    assert!(transport.flush().is_err());

    // Turning off CCC cannot expose unacknowledged notification bytes via
    // the destructive legacy read. Re-enabling and delayed ACKs must not
    // restore the retired stream.
    unsafe { peripheral_notify_rust(false) };
    assert!(unsafe { peripheral_read_rust(bytes.as_mut_ptr(), 20) } <= 0);
    unsafe { peripheral_notify_rust(true) };
    let ack = [1, 40, 0, 0, 0];
    assert_eq!(unsafe { peripheral_write_rust(ack.as_ptr(), 5, true) }, -1);
    assert!(transport.write(&[1]).is_err());
    assert_eq!(
        listener.service().unwrap_err().kind(),
        std::io::ErrorKind::NotConnected
    );
    listener.service().unwrap();
    assert!(listener.accept().unwrap().is_none());
    assert!(!CONNECTED.load(Ordering::Acquire));
    drop(transport);
    drop(listener);

    // A fresh legacy consumer can transfer bytes with no CCC subscription.
    // It cannot switch to framed notifications on the same connection.
    // Exercise each direction independently as the first legacy transfer.
    for ingress_first in [true, false] {
        let mut listener = open().unwrap();
        let mut transport = connect(&mut listener);
        assert!(!listener.notifying());
        if ingress_first {
            let incoming = [1, 2];
            assert_eq!(
                unsafe { peripheral_write_rust(incoming.as_ptr(), 2, false) },
                2
            );
            transport.read_exact(&mut bytes[..2]).unwrap();
            assert_eq!(bytes[..2], incoming);
        } else {
            transport.write_all(&[3, 4]).unwrap();
            assert_eq!(unsafe { peripheral_read_rust(bytes.as_mut_ptr(), 20) }, 2);
            assert_eq!(bytes[..2], [3, 4]);
        }
        unsafe { peripheral_notify_rust(false) };
        assert!(!listener.notifying());
        unsafe { peripheral_notify_rust(true) };
        assert!(transport.write(&[5]).is_err());
        if !ingress_first {
            // HCI can deliver disconnect before the owner handles its wake.
            peripheral_disconnect(std::ptr::null_mut());
        }
        assert_eq!(
            listener.service().unwrap_err().kind(),
            std::io::ErrorKind::NotConnected
        );
        listener.service().unwrap();
        assert!(listener.accept().unwrap().is_none());
        assert!(!CONNECTED.load(Ordering::Acquire));
    }
}
