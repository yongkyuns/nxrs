//! These host tests exercise the real Rust provider, not the target SPI ABI.
use super::*;
use std::{cell::RefCell, ffi::c_int, thread_local};

#[derive(Default)]
struct State {
    fd: c_int,
    fail_command: Option<u8>,
    writes: Vec<(u8, Vec<u8>)>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

#[no_mangle]
#[allow(unsafe_code)]
unsafe extern "C" fn display_spi_write(
    fd: c_int,
    frequency: u32,
    command: u8,
    data: *const u8,
    len: usize,
) -> c_int {
    assert_eq!(frequency, FREQUENCY_HZ);
    // SAFETY: the production caller supplies a live slice for this synchronous call.
    let data = unsafe { std::slice::from_raw_parts(data, len) };
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        state.fd = fd;
        state.writes.push((command, data.to_vec()));
        if state.fail_command == Some(command) {
            -1
        } else {
            0
        }
    })
}

#[test]
fn provider_ownership_errors_and_strip_transfer() {
    assert!(matches!(open_path("/dev/invalid\0node"), Err(Error::Io)));
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        assert!(state.writes.is_empty());
        state.fail_command = Some(0x3a);
    });
    assert!(matches!(open(), Err(Error::Io)));
    assert_closed(STATE.with(|state| state.borrow().fd));

    STATE.with(|state| state.borrow_mut().fail_command = None);
    let mut screen = open().unwrap();
    let fd = STATE.with(|state| state.borrow().fd);
    assert_eq!(
        screen.size(),
        Size {
            width: 320,
            height: 240
        }
    );
    assert!(matches!(open(), Err(Error::Busy)));
    std::thread::spawn(|| {
        assert!(matches!(open(), Err(Error::Busy)));
        STATE.with(|state| assert!(state.borrow().writes.is_empty()));
    })
    .join()
    .unwrap();

    let area = Rect {
        x: 12,
        y: 34,
        size: Size {
            width: 2,
            height: 2,
        },
    };
    let mut pixels = [0xf800, 0x07e0, 0x001f, 0xffff];
    STATE.with(|state| state.borrow_mut().writes.clear());
    screen.draw_strip(area, &mut pixels).unwrap();
    STATE.with(|state| {
        assert_eq!(
            state.borrow().writes,
            [
                (0x2a, vec![0, 12, 0, 13]),
                (0x2b, vec![0, 34, 0, 35]),
                (0x2c, vec![0xf8, 0, 0x07, 0xe0, 0, 0x1f, 0xff, 0xff]),
            ]
        );
        state.borrow_mut().fail_command = Some(0x2c);
    });
    assert_eq!(screen.draw(area, &[0; 4]), Err(Error::Io));
    assert!(matches!(open(), Err(Error::Busy)));
    drop(screen);
    assert_closed(fd);

    STATE.with(|state| state.borrow_mut().fail_command = None);
    drop(open().unwrap());
    assert_closed(STATE.with(|state| state.borrow().fd));
}

fn assert_closed(fd: c_int) {
    #[cfg(target_os = "linux")]
    assert!(std::fs::read_link(format!("/proc/self/fd/{fd}")).is_err());
    #[cfg(not(target_os = "linux"))]
    let _ = fd;
}
