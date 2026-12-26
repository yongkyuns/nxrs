//! Test the real Rust owner and FFI calls; target DMA and ABI remain separate checks.
#![allow(unsafe_code)]
use super::*;
use std::{
    os::fd::IntoRawFd,
    sync::{Condvar, LazyLock, MutexGuard},
    time::Duration,
};

#[derive(Default)]
struct State {
    fail_configure: bool,
    configured: Option<(u8, u8)>,
    geometry: Option<(u32, u32)>,
    geometry_failure: bool,
    completion: Option<usize>,
    malformed_samples: bool,
    stop_result: i32,
    reserved: bool,
    running: bool,
    buffers: usize,
    next_buffer: usize,
    descriptors: Vec<i32>,
    hold_submit: bool,
    submitted: bool,
    submitted_tokens: Vec<usize>,
    fail_submit_at: Option<usize>,
    hold_stop: bool,
    stop_entered: bool,
}

static STATE: LazyLock<(Mutex<State>, Condvar)> =
    LazyLock::new(|| (Mutex::new(State::default()), Condvar::new()));

fn state() -> MutexGuard<'static, State> {
    STATE.0.lock().unwrap()
}

fn still_owned() {
    assert!(matches!(Lease::acquire(), Err(DeviceError::Busy)));
}

#[no_mangle]
extern "C" fn audio_capture_queue(_: *const std::ffi::c_char, capacity: u32) -> i32 {
    still_owned();
    let count = state()
        .geometry
        .map_or(DEFAULT_BUFFER_COUNT, |(count, _)| count as usize);
    assert_eq!(capacity, (count + 2) as u32);
    let fd = File::open("/dev/null").unwrap().into_raw_fd();
    state().descriptors.push(fd);
    fd
}

#[no_mangle]
extern "C" fn audio_capture_unlink(_: *const std::ffi::c_char) -> i32 {
    0
}

#[no_mangle]
extern "C" fn audio_capture_reserve(fd: i32) -> i32 {
    still_owned();
    let mut state = state();
    assert!(!state.reserved);
    state.reserved = true;
    state.descriptors.push(fd);
    0
}

#[no_mangle]
extern "C" fn audio_capture_release(_: i32) -> i32 {
    still_owned();
    let mut state = state();
    assert!(state.reserved && !state.running && state.buffers == 0);
    state.reserved = false;
    0
}

#[no_mangle]
extern "C" fn audio_capture_configure(_: i32, rate: u32, channels: u8, bits: u8) -> i32 {
    assert_eq!(rate, SAMPLE_RATE_HZ);
    assert!(matches!((channels, bits), (2, 32) | (1, 16)));
    let mut state = state();
    state.configured = Some((channels, bits));
    if state.fail_configure {
        -1
    } else {
        0
    }
}

#[no_mangle]
unsafe extern "C" fn audio_capture_buffer_info(_: i32, count: *mut u32, bytes: *mut u32) -> i32 {
    let state = state();
    assert!(state.reserved && state.configured.is_some());
    if state.geometry_failure {
        return -1;
    }
    let Some((native_count, native_bytes)) = state.geometry else {
        return 2;
    };
    unsafe {
        *count = native_count;
        *bytes = native_bytes;
    }
    0
}

#[no_mangle]
extern "C" fn audio_capture_subscribe(_: i32, _: i32) -> i32 {
    0
}

#[no_mangle]
extern "C" fn audio_capture_unsubscribe(_: i32) -> i32 {
    still_owned();
    assert!(!state().running);
    0
}

#[no_mangle]
extern "C" fn audio_capture_start(_: i32) -> i32 {
    let mut state = state();
    let count = state
        .geometry
        .map_or(DEFAULT_BUFFER_COUNT, |(count, _)| count as usize);
    assert_eq!(state.buffers, count);
    state.running = true;
    0
}

#[no_mangle]
extern "C" fn audio_capture_stop(_: i32) -> i32 {
    still_owned();
    let mut state = state();
    state.stop_entered = true;
    STATE.1.notify_all();
    let (mut state, _) = STATE
        .1
        .wait_timeout_while(state, Duration::from_secs(10), |s| s.hold_stop)
        .unwrap();
    if state.hold_stop {
        return -1;
    }
    if state.stop_result == 0 {
        state.running = false;
    }
    state.stop_result
}

#[no_mangle]
unsafe extern "C" fn audio_capture_alloc(_: i32, bytes: u16, buffer: *mut usize) -> i32 {
    let mut state = state();
    assert_eq!(
        bytes,
        match state.configured {
            Some((2, 32)) => 2560,
            Some((1, 16)) => 640,
            _ => panic!("allocate before configure"),
        }
    );
    state.buffers += 1;
    state.next_buffer += 1;
    // SAFETY: the production caller supplies a live, initialized output slot.
    unsafe {
        *buffer = state.next_buffer;
    }
    0
}

#[no_mangle]
extern "C" fn audio_capture_free(_: i32, _: usize) -> i32 {
    still_owned();
    let mut state = state();
    assert!(!state.running);
    state.buffers -= 1;
    0
}

#[no_mangle]
extern "C" fn audio_capture_submit(_: i32, token: usize) -> i32 {
    let mut state = state();
    if state.fail_submit_at == Some(state.submitted_tokens.len()) {
        return -1;
    }
    state.submitted = true;
    state.submitted_tokens.push(token);
    STATE.1.notify_all();
    let (state, _) = STATE
        .1
        .wait_timeout_while(state, Duration::from_secs(10), |state| state.hold_submit)
        .unwrap();
    if state.hold_submit {
        -1
    } else {
        0
    }
}

#[no_mangle]
unsafe extern "C" fn audio_capture_event(_: i32, buffer: *mut usize) -> i32 {
    if let Some(token) = state().completion.take() {
        // SAFETY: the production caller supplies a live output slot.
        unsafe {
            *buffer = token;
        }
        1
    } else {
        2
    }
}

#[no_mangle]
extern "C" fn audio_capture_samples(_: usize, bytes: u16) -> *const u8 {
    static SAMPLES: [u8; 640] = {
        let mut bytes = [0; 640];
        let mut i = 0;
        while i < bytes.len() {
            bytes[i] = 0x34;
            bytes[i + 1] = 0xfe;
            i += 2;
        }
        bytes
    };
    assert_eq!(bytes, 640);
    if state().malformed_samples {
        std::ptr::null()
    } else {
        SAMPLES.as_ptr()
    }
}

#[test]
fn capture_and_stream_share_admission_through_failed_retirement_and_reopen() {
    state().fail_configure = true;
    assert!(matches!(open(), Err(DeviceError::Io)));
    assert!(!state().reserved);
    drop(Lease::acquire().expect("partial setup must release admission"));

    state().fail_configure = false;
    let mut capture = open().unwrap();
    assert!(matches!(open(), Err(DeviceError::Busy)));
    let mut ordered = super::ordered(|_| Ok(())).unwrap();
    assert_eq!(
        ordered.join(),
        Err(crate::OrderedError::Interrupted {
            fault: crate::OrderedFault::Capture {
                next_sample: 0,
                error: DeviceError::Busy,
            },
            retirement: None,
        })
    );
    state().stop_result = 1;
    assert_eq!(capture.stop(Instant::now()), Err(DeviceError::Timeout));
    assert_eq!(state().buffers, DEFAULT_BUFFER_COUNT);
    drop(capture);
    assert!(matches!(open(), Err(DeviceError::Busy)));
    still_owned();
    {
        let state = state();
        assert!(state.reserved && state.running);
    }

    state().stop_result = 0;
    let mut reopened = open().expect("a new open retries retained cleanup first");
    reopened.stop(Instant::now()).unwrap();
    assert_eq!(state().buffers, 0);
    assert!(!state().reserved);

    // Hold startup inside the real provider so the competing opens do not
    // depend on the host's scheduling or the capture read deadline.
    {
        let mut state = state();
        state.hold_submit = true;
        state.submitted = false;
    }
    let mut stream = stream().unwrap();
    let (started, _) = STATE
        .1
        .wait_timeout_while(state(), Duration::from_secs(2), |state| !state.submitted)
        .unwrap();
    assert!(started.submitted);
    drop(started);
    assert!(matches!(open(), Err(DeviceError::Busy)));
    let mut competing = super::stream().unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match competing.take() {
            Err(DeviceError::Busy) => break,
            Ok(None) if Instant::now() < deadline => std::thread::yield_now(),
            _ => panic!("competing stream did not report Busy"),
        }
    }
    assert_eq!(competing.stop(), Err(DeviceError::Busy));
    drop(competing);
    assert_eq!(stream.stop(), Err(DeviceError::Timeout));
    assert!(matches!(stream.take(), Err(DeviceError::Closed)));
    assert!(matches!(open(), Err(DeviceError::Busy)));
    assert_eq!(state().buffers, DEFAULT_BUFFER_COUNT);
    {
        let mut state = state();
        state.stop_result = -1;
        state.hold_submit = false;
        STATE.1.notify_all();
    }
    assert_eq!(stream.stop(), Err(DeviceError::Io));
    drop(stream);
    assert!(matches!(open(), Err(DeviceError::Io)));
    still_owned();
    assert_eq!(state().buffers, DEFAULT_BUFFER_COUNT);

    {
        let mut state = state();
        state.stop_result = 0;
        state.hold_stop = true;
        state.stop_entered = false;
    }
    let reopening = std::thread::spawn(|| {
        let mut reopened = open().unwrap();
        reopened.stop(Instant::now()).unwrap();
    });
    let (entered, _) = STATE
        .1
        .wait_timeout_while(state(), Duration::from_secs(5), |s| !s.stop_entered)
        .unwrap();
    assert!(entered.stop_entered);
    drop(entered);
    // A retry owns the retained source but must not hold the slot's mutex
    // across the native operation. Other callers still see Busy.
    assert!(matches!(open(), Err(DeviceError::Busy)));
    {
        let mut state = state();
        state.hold_stop = false;
        STATE.1.notify_all();
    }
    reopening.join().unwrap();
    assert_eq!(state().buffers, 0);
    assert!(!state().reserved);
    // The native STOP ioctl itself may stall after capture starts. A dropped
    // stream must leave the worker and its DMA buffers owned until it returns.
    {
        let mut state = state();
        state.hold_stop = true;
        state.stop_entered = false;
    }
    let mut stuck = super::stream().unwrap();
    let (entered, _) = STATE
        .1
        .wait_timeout_while(state(), Duration::from_secs(5), |s| !s.stop_entered)
        .unwrap();
    assert!(entered.stop_entered);
    drop(entered);
    assert_eq!(stuck.stop(), Err(DeviceError::Timeout));
    drop(stuck);
    assert!(matches!(open(), Err(DeviceError::Busy)));
    assert_eq!(state().buffers, DEFAULT_BUFFER_COUNT);
    {
        let mut state = state();
        state.hold_stop = false;
        STATE.1.notify_all();
    }
    let until = Instant::now() + Duration::from_secs(5);
    let fresh = loop {
        match open() {
            Ok(capture) => break capture,
            Err(DeviceError::Busy) if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(1))
            }
            _ => panic!("the detached audio owner did not retire"),
        }
    };
    drop(fresh);
    assert_eq!(state().buffers, 0);
    assert!(!state().reserved);
    drop(Lease::acquire().expect("completed retirement releases admission"));

    // Refuse unsupported geometry and genuine native errors before allocating.
    state().geometry_failure = true;
    assert!(matches!(
        open_configured("/dev/null", InputFormat::Mono16, None),
        Err(DeviceError::Io)
    ));
    state().geometry_failure = false;
    for geometry in [(1, 640), (4, 640), (3, 320), (3, 0)] {
        state().geometry = Some(geometry);
        assert!(matches!(
            open_configured("/dev/null", InputFormat::Mono16, None),
            Err(DeviceError::InvalidData)
        ));
        assert_eq!(state().buffers, 0);
        assert!(!state().reserved);
    }

    // Mono capture negotiates three distinct buffers and the matching queue.
    state().geometry = Some((3, 640));
    state().submitted_tokens.clear();
    state().fail_submit_at = Some(2);
    state().stop_result = 1;
    assert!(matches!(
        open_configured("/dev/null", InputFormat::Mono16, None),
        Err(DeviceError::Io)
    ));
    assert_eq!(state().submitted_tokens.len(), 2);
    assert_eq!(state().buffers, MAX_BUFFER_COUNT);
    {
        let state = state();
        assert!(state.reserved && state.running);
    }
    assert!(matches!(
        open_configured("/dev/null", InputFormat::Mono16, None),
        Err(DeviceError::Busy)
    ));
    state().stop_result = 0;
    state().fail_submit_at = None;
    state().submitted_tokens.clear();
    let mut mono = open_configured("/dev/null", InputFormat::Mono16, None).unwrap();
    assert_eq!(state().configured, Some((1, 16)));
    assert_eq!(state().buffers, MAX_BUFFER_COUNT);
    let last = state().next_buffer;
    assert_eq!(state().submitted_tokens, [last - 2, last - 1, last]);
    let mut samples = [0; SAMPLES_PER_BLOCK];
    for (index, token) in (last - 2..=last).enumerate() {
        state().completion = Some(token);
        nuttx::ready_once();
        let frame = mono
            .read(Instant::now() + Duration::from_secs(1), &mut samples)
            .unwrap();
        assert_eq!(frame.first_sample, (index * SAMPLES_PER_BLOCK) as u64);
        assert_eq!(samples, [-460; SAMPLES_PER_BLOCK]);
    }
    assert_eq!(
        state().submitted_tokens,
        [last - 2, last - 1, last, last - 2, last - 1, last]
    );
    state().malformed_samples = true;
    state().completion = Some(last);
    nuttx::ready_once();
    assert_eq!(
        mono.read(Instant::now() + Duration::from_secs(1), &mut samples),
        Err(DeviceError::InvalidData)
    );
    assert_eq!(
        mono.read(Instant::now(), &mut samples),
        Err(DeviceError::InvalidData)
    );
    state().stop_result = 3;
    assert_eq!(
        mono.stop(Instant::now() + Duration::from_secs(1)),
        Err(DeviceError::Timeout)
    );
    assert_eq!(state().buffers, MAX_BUFFER_COUNT);
    state().stop_result = 0;
    mono.stop(Instant::now()).unwrap();
    assert_eq!(state().buffers, 0);
    assert!(!state().reserved);
    drop(Lease::acquire().expect("mono cleanup releases admission"));
    #[cfg(target_os = "linux")]
    for fd in &state().descriptors {
        assert!(std::fs::read_link(format!("/proc/self/fd/{fd}")).is_err());
    }
}
