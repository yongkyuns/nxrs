//! The actual watch runtime with native LCDDEV and UINPUT touch endpoints.
mod support;
use support::*;

fn main() {
    let watch = WatchFixture::start();
    // Missing optional IMU: the first row of the "--" step value is blank.
    wait_pixels(&[pixel(20, 166, CARD), pixel(23, 161, CARD)]);
    watch.tap(120);
    check_page(120, activity_content());
    watch.tap(170);
    check_page(
        170,
        [
            pixel(92, 49, BACKGROUND),
            pixel(98, 49, 0xef7d),
            pixel(12, 190, CARD),
        ],
    );
    watch.tap(70);
    check_page(70, home_content());
    watch.finish();
    println!("SMARTWATCH PASS native LCDDEV pixels, UINPUT tabs and joined touch retirement");
}
