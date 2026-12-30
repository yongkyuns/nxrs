use led::{DeviceError, Led};
use std::{thread, time::Duration};

fn main() -> Result<(), DeviceError> {
    let mut leds = led::open()?;
    leds.supported().validate(0)?;

    let result = blink(&mut leds);
    if result.is_err() {
        if let Err(error) = leds.set(0, false) {
            eprintln!("LED cleanup failed: {error:?}");
        }
    }
    result
}

fn blink(leds: &mut impl Led) -> Result<(), DeviceError> {
    let half_period = Duration::from_millis(500);

    for _ in 0..3 {
        leds.set(0, true)?;
        println!("LED on");
        thread::sleep(half_period);

        leds.set(0, false)?;
        println!("LED off");
        thread::sleep(half_period);
    }

    Ok(())
}
