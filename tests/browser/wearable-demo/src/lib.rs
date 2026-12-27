//! Browser-only ABI. The models use the same Rust application objects as firmware.
#![allow(dead_code)]
mod devices;
#[path = "../../../support/panel.rs"]
mod panel;
mod voice;
mod watch;

use std::cell::RefCell;
thread_local! {
    static WATCH: RefCell<watch::Demo> = RefCell::new(watch::Demo::new());
    static VOICE: RefCell<voice::Demo> = RefCell::new(voice::Demo::new());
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
