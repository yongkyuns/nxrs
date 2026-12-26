use display::{Device, Display, Error, Rect, Size};

fn main() {
    let primary = device::display::primary_display();
    let named = device::display::display();
    assert_eq!(primary.id(), "display");
    assert!(std::ptr::eq(primary, named));
    let mut screen = primary.open().expect("open named display");
    assert!(matches!(named.open(), Err(Error::Busy)));
    assert!(matches!(display::open(), Err(Error::Busy)));
    let size = screen.size();
    let expected_width = std::env::args()
        .nth(1)
        .map(|width| width.parse::<u16>().expect("expected display width"))
        .unwrap_or(320);
    assert!(matches!(expected_width, 240 | 320));
    assert_eq!(
        size,
        Size {
            width: expected_width,
            height: 240
        }
    );
    let scanline = Size {
        width: size.width,
        height: 1,
    };
    assert_eq!(
        screen.draw(
            Rect {
                x: size.width,
                y: 0,
                size: scanline
            },
            &[]
        ),
        Err(Error::InvalidRegion)
    );

    let mut row = [0; 320];
    let row = &mut row[..usize::from(size.width)];
    let colors = [0xf800, 0x07e0, 0x001f, 0xffff];
    let width = row.len();
    for (index, pixel) in row.iter_mut().enumerate() {
        *pixel = colors[index * colors.len() / width];
    }
    for y in 0..size.height {
        screen
            .draw(
                Rect {
                    x: 0,
                    y,
                    size: scanline,
                },
                row,
            )
            .unwrap();
    }
    screen
        .draw(
            Rect {
                x: 0,
                y: 0,
                size: Size {
                    width: 8,
                    height: 8,
                },
            },
            &[0; 64],
        )
        .unwrap();
    screen
        .draw_strip(
            Rect {
                x: 0,
                y: 0,
                size: Size {
                    width: 4,
                    height: 2,
                },
            },
            &mut [0xf81f; 8],
        )
        .unwrap();
    drop(screen);

    let screen = display::open().expect("open default display after named drop");
    assert!(matches!(primary.open(), Err(Error::Busy)));
    assert!(matches!(named.open(), Err(Error::Busy)));
    drop(screen);
    drop(named.open().expect("reopen named display"));
    println!("DISPLAY OWNERSHIP PASS named/default");
    println!("DISPLAY PASS {}x{} RGB565", size.width, size.height);
}
