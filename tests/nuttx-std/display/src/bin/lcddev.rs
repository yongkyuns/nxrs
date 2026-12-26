//! Exercise the selected native LCDDEV provider against a headless panel.
use display::{Device, Display, Error, Rect, Size};

unsafe extern "C" {
    fn lcd_lab_reset();
    fn lcd_lab_wrong_format(wrong: bool);
    fn lcd_lab_fail_next();
    fn lcd_lab_check() -> i32;
}

fn main() {
    let primary = device::display::primary_display();
    // SAFETY: Test-only controls reset the model when no display is open.
    unsafe {
        lcd_lab_reset();
        lcd_lab_wrong_format(true);
    }
    assert!(matches!(primary.open(), Err(Error::Unsupported)));
    // SAFETY: No active display owns the test panel.
    unsafe { lcd_lab_wrong_format(false) };
    let mut screen = primary.open().expect("open LCDDEV");
    assert_eq!(
        screen.size(),
        Size {
            width: 240,
            height: 240
        }
    );
    assert!(matches!(display::open(), Err(Error::Busy)));

    let strip = Rect {
        x: 0,
        y: 0,
        size: Size {
            width: 240,
            height: 8,
        },
    };
    let mut pixels = [0u16; 240 * 8];
    for row in pixels.chunks_exact_mut(240) {
        row[..80].fill(0xf800);
        row[80..160].fill(0x07e0);
        row[160..].fill(0x001f);
    }
    screen.draw_strip(strip, &mut pixels).unwrap();
    assert_eq!(screen.draw(strip, &[0]), Err(Error::InvalidPixelCount));
    let corner = Rect {
        x: 238,
        y: 237,
        size: Size {
            width: 2,
            height: 3,
        },
    };
    assert_eq!(
        screen.draw(Rect { x: 239, ..corner }, &[0; 6]),
        Err(Error::InvalidRegion)
    );
    assert_eq!(
        screen.draw(
            Rect {
                x: u16::MAX,
                ..corner
            },
            &[0; 6]
        ),
        Err(Error::InvalidRegion)
    );

    // SAFETY: The single fixture task requests a partial failure in its next draw.
    unsafe { lcd_lab_fail_next() };
    assert_eq!(screen.draw(corner, &[0xdead; 6]), Err(Error::Io));
    screen
        .draw(corner, &[0xffff, 0xf81f, 0x07ff, 0x1234, 0xabcd, 0x001f])
        .unwrap();
    drop(screen);
    drop(display::open().expect("reopen LCDDEV"));
    // SAFETY: The owner has released the panel and the fixture checks its own pixels.
    assert_eq!(unsafe { lcd_lab_check() }, 0);
    println!("LCDDEV PASS 240x240 RGB565 independent pixel and ownership checks");
}
