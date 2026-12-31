use led::{DeviceError, Led};
use std::{thread, time::Duration};

fn main() -> Result<(), DeviceError> {
    let mut leds = led::open()?;
    leds.set(0, true)?;
    println!("LED on");
    thread::sleep(Duration::from_millis(500));
    leds.set(0, false)?;
    println!("LED off");
    Ok(())
}
