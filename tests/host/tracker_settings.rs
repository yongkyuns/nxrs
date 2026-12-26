//! Isolated host policy witness. Native storage, logger setup and output are
//! excluded; first/repeated windows cover the actual app function and codec.
#![forbid(unsafe_code)]

extern crate self as settings;
pub use settings_hal::{Error, Store};

#[allow(dead_code)]
#[path = "../../app/motion-tracker/src/error.rs"]
mod error;
#[allow(dead_code)]
#[path = "../../app/motion-tracker/src/preferences.rs"]
mod preferences;

use nxrs_allocation_probe::{begin_measurement, Tracking};
use preferences::Interval;
use std::alloc::System;
use std::fmt::Write as _;
#[allow(unused_imports)] // The original allocating implementation returns io::Error.
use std::io;
use std::sync::Mutex;
use text::Text;

include!(env!("TRACKER_SETTINGS_FUNCTION"));

#[global_allocator]
static ALLOCATOR: Tracking<System> = Tracking::new(System);

#[derive(Clone, Copy)]
struct State {
    open: Result<(), Error>,
    stored: Result<Option<[u8; 3]>, Error>,
    save: Result<(), Error>,
    calls: [usize; 3],
    written: Option<[u8; 3]>,
}

impl State {
    const EMPTY: Self = Self {
        open: Ok(()),
        stored: Ok(None),
        save: Ok(()),
        calls: [0; 3],
        written: None,
    };
}

static STATE: Mutex<State> = Mutex::new(State::EMPTY);

pub struct Memory;

pub fn open() -> Result<Memory, Error> {
    let mut state = STATE.lock().unwrap();
    state.calls[0] += 1;
    state.open?;
    Ok(Memory)
}

impl Store for Memory {
    fn get(&mut self, key: &str, output: &mut [u8]) -> Result<Option<usize>, Error> {
        assert_eq!(key, "motion.interval");
        let mut state = STATE.lock().unwrap();
        state.calls[1] += 1;
        Ok(state.stored?.map(|record| {
            output.copy_from_slice(&record);
            record.len()
        }))
    }

    fn set(&mut self, key: &str, value: &[u8]) -> Result<(), Error> {
        assert_eq!(key, "motion.interval");
        let mut state = STATE.lock().unwrap();
        state.calls[2] += 1;
        state.written = Some(value.try_into().unwrap());
        state.save
    }

    fn remove(&mut self, _: &str) -> Result<(), Error> {
        panic!("preferences must not delete records")
    }
}

fn case(
    name: &str,
    phase: &str,
    state: State,
    requested: Option<Interval>,
    expected: Result<Interval, &[u8]>,
    calls: [usize; 3],
) -> bool {
    *STATE.lock().unwrap() = state;
    let before = ALLOCATOR.snapshot();
    let result = preferences(requested);
    match (result, expected) {
        (Ok(actual), Ok(expected)) => assert_eq!(actual, expected),
        (Err(error), Err(expected)) => {
            let mut message = Text::<128>::new();
            write!(message, "{error}").unwrap();
            assert_eq!(message.bytes(), expected);
            let mut full = Text::<1>::new();
            assert!(write!(full, "{error}").is_err());
        }
        other => panic!("unexpected settings result: {other:?}"),
    }
    let after = ALLOCATOR.snapshot();
    let no_calls = after.no_allocator_calls_since(before).is_ok();
    after.report(before, "motion-tracker", name, phase);
    let state = STATE.lock().unwrap();
    assert_eq!(state.calls, calls);
    assert_eq!(state.written, (calls[2] != 0).then_some([1, 244, 1]));
    no_calls
}

fn main() {
    begin_measurement();
    let interval = Interval::new(500).unwrap();
    let mut zero_call_windows = 0;
    for phase in ["first-use", "repeat"] {
        for (name, stored, requested, expected, writes) in [
            ("missing-default", Ok(None), None, Interval::DEFAULT, 0),
            ("stored-value", Ok(Some([1, 244, 1])), None, interval, 0),
            (
                "corrupt-value-default",
                Ok(Some([2, 244, 1])),
                None,
                Interval::DEFAULT,
                0,
            ),
            (
                "read-error-default",
                Err(Error::Io),
                None,
                Interval::DEFAULT,
                0,
            ),
            (
                "missing-explicit-default",
                Ok(None),
                Some(Interval::DEFAULT),
                Interval::DEFAULT,
                0,
            ),
            (
                "missing-explicit-value",
                Ok(None),
                Some(interval),
                interval,
                1,
            ),
            (
                "unchanged-value",
                Ok(Some([1, 244, 1])),
                Some(interval),
                interval,
                0,
            ),
            (
                "changed-value",
                Ok(Some([1, 200, 0])),
                Some(interval),
                interval,
                1,
            ),
            (
                "corrupt-value-repaired",
                Ok(Some([2, 244, 1])),
                Some(interval),
                interval,
                1,
            ),
            (
                "read-error-repaired",
                Err(Error::Io),
                Some(interval),
                interval,
                1,
            ),
        ] {
            zero_call_windows += usize::from(case(
                name,
                phase,
                State {
                    stored,
                    ..State::EMPTY
                },
                requested,
                Ok(expected),
                [1, 1, writes],
            ));
        }
        for (cause, message, names) in [
            (
                Error::Unsupported,
                "save tracker settings: Unsupported",
                [
                    "open-unsupported-default",
                    "open-unsupported-explicit",
                    "save-unsupported",
                ],
            ),
            (
                Error::InvalidInput,
                "save tracker settings: InvalidInput",
                [
                    "open-invalid-default",
                    "open-invalid-explicit",
                    "save-invalid",
                ],
            ),
            (
                Error::BufferTooSmall,
                "save tracker settings: BufferTooSmall",
                ["open-small-default", "open-small-explicit", "save-small"],
            ),
            (
                Error::Full,
                "save tracker settings: Full",
                ["open-full-default", "open-full-explicit", "save-full"],
            ),
            (
                Error::Corrupt,
                "save tracker settings: Corrupt",
                [
                    "open-corrupt-default",
                    "open-corrupt-explicit",
                    "save-corrupt",
                ],
            ),
            (
                Error::Io,
                "save tracker settings: Io",
                ["open-io-default", "open-io-explicit", "save-io"],
            ),
        ] {
            let expected = if cause == Error::Unsupported {
                Ok(interval)
            } else {
                Err(message.as_bytes())
            };
            let failed_open = State {
                open: Err(cause),
                ..State::EMPTY
            };
            zero_call_windows += usize::from(case(
                names[0],
                phase,
                failed_open,
                None,
                Ok(Interval::DEFAULT),
                [1, 0, 0],
            ));
            zero_call_windows += usize::from(case(
                names[1],
                phase,
                failed_open,
                Some(interval),
                expected,
                [1, 0, 0],
            ));
            zero_call_windows += usize::from(case(
                names[2],
                phase,
                State {
                    save: Err(cause),
                    ..State::EMPTY
                },
                Some(interval),
                expected,
                [1, 1, 1],
            ));
        }
    }

    // Retain the actual previous expression as an allocating positive control.
    for phase in ["first-use", "repeat"] {
        let before = ALLOCATOR.snapshot();
        let error = std::hint::black_box(Error::Full);
        let old = std::hint::black_box(io::Error::other(format!(
            "save tracker settings: {error:?}"
        )));
        let after = ALLOCATOR.snapshot();
        assert!(after.alloc > before.alloc);
        assert!(after.no_allocator_calls_since(before).is_err());
        after.report(before, "motion-tracker", "previous-wrapper-control", phase);
        drop(old);
    }
    println!("SETTINGS_POLICY cases=56 zero_call_windows={zero_call_windows} controls=2");
    assert_eq!(
        zero_call_windows, 56,
        "preferences must not allocate fault wrappers"
    );
}
