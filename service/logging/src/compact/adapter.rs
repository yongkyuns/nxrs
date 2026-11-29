//! The only unsafe boundary: defmt's global-logger trait and ELF metadata attribute.
//! Mutex ownership remains in ordinary task-local Rust values; no global mutable
//! pointer, target-specific ABI, interrupt masking, or I/O is used here.
#![allow(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

use std::cell::RefCell;
use std::sync::{Mutex, MutexGuard, TryLockError};

use crate::compact::{Batch, State, IDENTITY};

#[used]
#[unsafe(link_section = ".nxrs_log_identity")]
static DICTIONARY_ID: [u8; 32] = IDENTITY;

static STORE: Mutex<State> = Mutex::new(State::new());

std::thread_local! {
    static ACTIVE: RefCell<Option<MutexGuard<'static, State>>> = const { RefCell::new(None) };
}

pub(crate) fn initialize() {
    ACTIVE.with(|_| {});
    drop(STORE.lock().expect("compact log mutex poisoned"));
}

pub(crate) fn try_drain(batch: &mut Batch) -> bool {
    match STORE.try_lock() {
        Ok(mut state) => {
            state.drain(batch);
            true
        }
        Err(TryLockError::WouldBlock | TryLockError::Poisoned(_)) => false,
    }
}

#[defmt::global_logger]
struct Logger;

// SAFETY: the logger is private and restricted to ordinary task contexts. Each
// successful acquire stores the mutex guard in that same task's TLS. Reentrant
// acquire panics before trying the mutex. The unsafe write/release/flush calls
// come from defmt only while this task owns the guard; release takes and drops it
// on the acquiring task. No task can concurrently mutate the encoder or store.
// Interrupt/signal handlers must not call the selected macros: a standard mutex
// cannot provide their execution-context guarantees.
unsafe impl defmt::Logger for Logger {
    fn acquire() {
        ACTIVE.with(|active| {
            let mut active = active.borrow_mut();
            assert!(active.is_none(), "recursive compact logging");
            let mut state = STORE.lock().expect("compact log mutex poisoned");
            state.start();
            *active = Some(state);
        });
    }

    unsafe fn write(bytes: &[u8]) {
        ACTIVE.with(|active| {
            active
                .borrow_mut()
                .as_mut()
                .expect("compact log write without acquire")
                .write(bytes);
        });
    }

    unsafe fn release() {
        ACTIVE.with(|active| {
            let mut state = active
                .borrow_mut()
                .take()
                .expect("compact log release without acquire");
            state.finish();
        });
    }

    unsafe fn flush() {
        // Retention does not own a transport. Waiting here for a reader would
        // violate the bounded-store contract when telemetry is disconnected.
    }
}
