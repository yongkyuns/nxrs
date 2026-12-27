//! Browser-only ABI. The models use the same Rust application objects as firmware.
#![allow(dead_code)]
mod devices;
#[path = "../../../support/panel.rs"]
mod panel;
mod phone;
mod sensors;
mod voice;
mod watch;

use std::cell::RefCell;
thread_local! {
    static WATCH_FLASH: devices::Nor = devices::Nor::new(32);
    static VOICE_FLASH: devices::Nor = devices::Nor::new(64);
    static WATCH: RefCell<watch::Demo> = RefCell::new(WATCH_FLASH.with(|flash| watch::Demo::new(flash.clone())));
    static VOICE: RefCell<voice::Demo> = RefCell::new(VOICE_FLASH.with(|flash| voice::Demo::new(flash.clone())));
    static STATUS: RefCell<String> = const { RefCell::new(String::new()) };
}
#[unsafe(no_mangle)]
pub extern "C" fn advance(app: u32, ms: u32) {
    if app == 0 {
        WATCH.with_borrow_mut(|demo| demo.advance(ms));
    } else {
        VOICE.with_borrow_mut(|demo| demo.advance(ms));
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn control(app: u32, command: u32, value: u32) {
    if app == 0 {
        WATCH.with_borrow_mut(|demo| demo.control(command, value));
    } else {
        VOICE.with_borrow_mut(|demo| demo.control(command, value));
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn touch(event: u32, x: u16, y: u16) {
    WATCH.with_borrow_mut(|demo| demo.touch(event, x, y));
}
#[unsafe(no_mangle)]
pub extern "C" fn button(pressed: u32) {
    VOICE.with_borrow_mut(|demo| demo.button(pressed != 0));
}
#[unsafe(no_mangle)]
pub extern "C" fn pixels() -> *const u16 {
    WATCH.with_borrow(|demo| demo.pixels())
}
#[unsafe(no_mangle)]
pub extern "C" fn microphone_ptr() -> *mut i16 {
    VOICE.with_borrow_mut(voice::Demo::microphone_ptr)
}
#[unsafe(no_mangle)]
pub extern "C" fn microphone_started(session: u32) -> bool {
    VOICE.with_borrow_mut(|demo| demo.microphone_started(u64::from(session)))
}
#[unsafe(no_mangle)]
pub extern "C" fn microphone_block(session: u32, first_sample: u32) -> bool {
    VOICE.with_borrow_mut(|demo| demo.microphone_block(u64::from(session), u64::from(first_sample)))
}
#[unsafe(no_mangle)]
pub extern "C" fn microphone_fault(session: u32) {
    VOICE.with_borrow_mut(|demo| demo.microphone_fault(u64::from(session)));
}
#[unsafe(no_mangle)]
pub extern "C" fn audio_ptr() -> *const i16 {
    VOICE.with_borrow(|demo| demo.audio().as_ptr())
}
#[unsafe(no_mangle)]
pub extern "C" fn audio_len() -> usize {
    VOICE.with_borrow(|demo| demo.audio().len())
}
#[unsafe(no_mangle)]
pub extern "C" fn status(app: u32) -> *const u8 {
    let value = if app == 0 {
        WATCH.with_borrow(|demo| demo.status())
    } else {
        VOICE.with_borrow_mut(|demo| demo.status())
    };
    STATUS.with_borrow_mut(|buffer| {
        *buffer = value.to_string();
        buffer.as_ptr()
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn status_len() -> usize {
    STATUS.with_borrow(|buffer| buffer.len())
}

/// Export the fixed flash backing store for a reboot of the browser fixture.
/// Restore bytes into a fresh instance before calling any app entry point.
#[unsafe(no_mangle)]
pub extern "C" fn flash_ptr(app: u32) -> *mut u8 {
    if app == 0 {
        WATCH_FLASH.with(devices::Nor::bytes)
    } else {
        VOICE_FLASH.with(devices::Nor::bytes)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn flash_len(app: u32) -> usize {
    if app == 0 {
        WATCH_FLASH.with(devices::Nor::len)
    } else {
        VOICE_FLASH.with(devices::Nor::len)
    }
}
