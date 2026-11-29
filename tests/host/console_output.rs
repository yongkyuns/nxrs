//! Actual provider sources with the native adapter linked by test_console_output.
//! The only replaced native operation is ioctl; no host console is opened.
#![allow(dead_code)]

#[path = "../../hal/console/src/ownership.rs"]
mod ownership;
#[path = "../../hal/console/src/platform/nuttx/mod.rs"]
mod provider;
#[path = "../../hal/console/src/platform/unbound.rs"]
mod unbound;

unsafe extern "C" {
    static test_calls: std::ffi::c_int;
}

#[test]
fn another_device_is_invalid_before_native_configuration() {
    let error = match provider::try_output() {
        Ok(_) => panic!("the record writer admitted another device"),
        Err(error) => error,
    };
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    // SAFETY: this witness is the only caller of the linked ioctl fake; the
    // rejected factory must never reach it.
    assert_eq!(unsafe { test_calls }, 0);
}

#[test]
fn the_unbound_provider_keeps_the_headless_fallback_distinct() {
    let error = match unbound::try_output() {
        Ok(_) => panic!("the unbound provider admitted output"),
        Err(error) => error,
    };
    assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
}
