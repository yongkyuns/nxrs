//! The actual watch runtime with native LCDDEV and UINPUT touch endpoints.
use nxrs_smartwatch::Failure;
use std::{fs::OpenOptions, os::fd::AsRawFd, sync::mpsc, thread, time::Duration};
use touch::Session;

#[repr(C)]
struct Pixel {
    x: u16,
    y: u16,
    value: u16,
}

unsafe extern "C" {
    fn lcd_lab_reset();
    fn lcd_lab_wait_pixels(pixels: *const Pixel, count: usize, timeout_ms: u32) -> i32;
    fn smartwatch_lab_touch(fd: i32, pressed: bool, x: i16, y: i16) -> i32;
}

const BACKGROUND: u16 = 0x0841;
const CARD: u16 = 0x1924;
const WHITE: u16 = 0xffff;
const ACCENT: u16 = 0x4f5a;

fn pixel(x: u16, y: u16, value: u16) -> Pixel {
    Pixel { x, y, value }
}

fn check_page(tab: u16, content: [Pixel; 3]) {
    let [a, b, c] = content;
    let expected = [
        pixel(70, 201, if tab == 70 { ACCENT } else { CARD }),
        pixel(120, 201, if tab == 120 { ACCENT } else { CARD }),
        pixel(170, 201, if tab == 170 { ACCENT } else { CARD }),
        pixel(0, 239, CARD),
        a,
        b,
        c,
    ];
    // SAFETY: The model reads these borrowed expected pixels until the bounded wait returns.
    assert_eq!(
        unsafe { lcd_lab_wait_pixels(expected.as_ptr(), expected.len(), 5000) },
        0,
        "panel did not reach tab {tab}"
    );
}

fn tap(fd: i32, x: i16) {
    // SAFETY: The fixture retains its valid UINPUT writer descriptor through both writes.
    unsafe {
        assert_eq!(smartwatch_lab_touch(fd, true, x, 222), 0);
        assert_eq!(smartwatch_lab_touch(fd, false, x, 222), 0);
    }
}

fn main() {
    // SAFETY: The model is reset before the sole watch owner starts.
    unsafe { lcd_lab_reset() };
    let input = OpenOptions::new()
        .write(true)
        .open("/dev/utouch")
        .expect("native UINPUT writer");
    let (completed, done) = mpsc::sync_channel(1);
    let owner = thread::Builder::new()
        .stack_size(12288)
        .spawn(move || {
            completed.send(nxrs_smartwatch::run()).unwrap();
        })
        .unwrap();
    let home = || {
        [
            pixel(109, 62, WHITE),
            pixel(52, 49, BACKGROUND),
            pixel(12, 190, CARD),
        ]
    };
    check_page(70, home());
    assert!(matches!(display::open(), Err(display::Error::Busy)));
    assert!(matches!(touch::open(|_| true), Err(touch::Error::Busy)));

    // The fixture checks fixed points in the clock colon, the two page headings,
    // the selected tab and content area, without using the watch renderer as its oracle.
    tap(input.as_raw_fd(), 120);
    check_page(
        120,
        [
            pixel(52, 49, WHITE),
            pixel(70, 49, WHITE),
            pixel(12, 190, CARD),
        ],
    );
    tap(input.as_raw_fd(), 170);
    check_page(
        170,
        [
            pixel(52, 49, BACKGROUND),
            pixel(70, 49, WHITE),
            pixel(12, 190, BACKGROUND),
        ],
    );
    tap(input.as_raw_fd(), 70);
    check_page(70, home());

    // A native report with an invalid coordinate terminates the actual touch worker.
    // SAFETY: The UINPUT descriptor is live, and the native sample contains one contact.
    assert_eq!(
        unsafe { smartwatch_lab_touch(input.as_raw_fd(), true, -1, 5) },
        0
    );
    assert!(matches!(
        done.recv_timeout(Duration::from_secs(5))
            .expect("watch retirement"),
        Err(Failure::Touch(touch::Error::InvalidReport))
    ));
    owner.join().unwrap();
    drop(input);

    drop(display::open().expect("display owner released"));
    let mut touch = touch::open(|_| false).expect("touch owner released");
    touch.request_stop().unwrap();
    touch.join().unwrap();
    println!("SMARTWATCH PASS native LCDDEV pixels, UINPUT tabs and joined touch retirement");
}
