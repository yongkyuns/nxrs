//! Native watch fixture helpers used with the same production runtime.
use nxrs_smartwatch::Failure;
use std::{
    fs::{File, OpenOptions},
    os::fd::AsRawFd,
    sync::mpsc,
    thread,
    time::Duration,
};
use touch::Session;

#[repr(C)]
pub struct Pixel {
    x: u16,
    y: u16,
    value: u16,
}

unsafe extern "C" {
    fn lcd_lab_reset();
    fn lcd_lab_wait_pixels(pixels: *const Pixel, count: usize, timeout_ms: u32) -> i32;
    fn smartwatch_lab_touch(fd: i32, pressed: bool, x: i16, y: i16) -> i32;
}

pub const BACKGROUND: u16 = 0x0841;
pub const CARD: u16 = 0x1924;
pub const WHITE: u16 = 0xffff;
pub const MUTED: u16 = 0x9cf3;
pub const ACCENT: u16 = 0x4f5a;

pub fn pixel(x: u16, y: u16, value: u16) -> Pixel {
    Pixel { x, y, value }
}

pub fn check_page(tab: u16, content: [Pixel; 3]) {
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
    wait_pixels(&expected);
}

pub fn wait_pixels(expected: &[Pixel]) {
    wait_pixels_for(expected, 5000);
}

pub fn wait_pixels_for(expected: &[Pixel], timeout_ms: u32) {
    // SAFETY: The model reads these borrowed expected pixels until the bounded wait returns.
    assert_eq!(
        unsafe { lcd_lab_wait_pixels(expected.as_ptr(), expected.len(), timeout_ms) },
        0,
        "panel did not reach expected pixels"
    );
}

pub fn home_content() -> [Pixel; 3] {
    [
        pixel(109, 62, WHITE),
        pixel(52, 49, BACKGROUND),
        pixel(12, 190, CARD),
    ]
}

pub fn activity_content() -> [Pixel; 3] {
    [
        pixel(52, 49, WHITE),
        pixel(70, 49, WHITE),
        pixel(12, 190, CARD),
    ]
}

pub struct WatchFixture {
    input: File,
    owner: thread::JoinHandle<()>,
    done: mpsc::Receiver<Result<(), Failure>>,
}

impl WatchFixture {
    pub fn start() -> Self {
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
        check_page(70, home_content());
        assert!(matches!(display::open(), Err(display::Error::Busy)));
        assert!(matches!(touch::open(|_| true), Err(touch::Error::Busy)));
        Self { input, owner, done }
    }

    pub fn tap(&self, x: i16) {
        self.tap_at(x, 222);
    }

    pub fn tap_at(&self, x: i16, y: i16) {
        // SAFETY: The fixture retains its valid UINPUT writer descriptor through both writes.
        unsafe {
            assert_eq!(
                smartwatch_lab_touch(self.input.as_raw_fd(), true, x, y),
                0
            );
            assert_eq!(
                smartwatch_lab_touch(self.input.as_raw_fd(), false, x, y),
                0
            );
        }
    }

    pub fn finish(self) {
        // SAFETY: The live UINPUT descriptor accepts a native sample containing one invalid coordinate.
        assert_eq!(
            unsafe { smartwatch_lab_touch(self.input.as_raw_fd(), true, -1, 5) },
            0
        );
        assert!(matches!(
            self.done
                .recv_timeout(Duration::from_secs(5))
                .expect("watch retirement"),
            Err(Failure::Touch(touch::Error::InvalidReport))
        ));
        self.owner.join().unwrap();
        drop(self.input);
        drop(display::open().expect("display owner released"));
        let mut touch = touch::open(|_| false).expect("touch owner released");
        touch.request_stop().unwrap();
        touch.join().unwrap();
    }
}
