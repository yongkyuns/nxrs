use flash::Partition;
use rtc::Clock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use watchdog::{ArmedWatchdog, RuntimeWatchdog};

#[cfg(target_os = "nuttx")]
mod io;

fn flash_reset(write: bool) {
    let mut flash = flash::open().expect("open scratch partition");
    let geometry = flash.geometry();
    assert_eq!(geometry.capacity, 64 * 1024);
    assert!(geometry.erase_size <= geometry.capacity / 2);
    assert!(geometry.program_size <= geometry.erase_size);
    let start = geometry.capacity - 2 * geometry.erase_size;
    let pattern: Vec<_> = (0..geometry.program_size)
        .map(|index| (index as u8).wrapping_mul(29).wrapping_add(73))
        .collect();
    let mut observed = vec![0; pattern.len()];
    if write {
        flash.erase(start, 2 * geometry.erase_size).unwrap();
        flash.program(start, &pattern).unwrap();
    }
    flash.read(start, &mut observed).unwrap();
    assert_eq!(observed, pattern);
    flash
        .read(start + geometry.erase_size, &mut observed)
        .unwrap();
    assert!(observed.iter().all(|&byte| byte == 0xff));
    if write {
        drop(flash);
        let _timer = watchdog::arm(Duration::from_secs(3)).expect("arm watchdog");
        println!("FLASH RESET ARMED bytes={}", pattern.len());
        std::thread::sleep(Duration::from_secs(8));
        panic!("watchdog did not reset");
    }
    assert_eq!(boot::reset_cause(), Ok(boot::ResetCause::MainWatchdog));
    flash.erase(start, geometry.erase_size).unwrap();
    println!("FLASH RESET PASS bytes={}", pattern.len());
}

// SIM-only fixture for the independent boot-map construction contract.
fn mapped_flash() {
    use flash::construction::open_mapped;
    const PATH: &str = "/dev/peripheral-mapped";
    const CAPACITY: u32 = 64 * 1024;
    assert!(matches!(
        open_mapped("/dev/peripheral-flash", CAPACITY),
        Err(flash::Error::Busy)
    ));
    assert!(matches!(
        open_mapped(PATH, CAPACITY - 1),
        Err(flash::Error::Unsupported)
    ));
    let mut data = flash::open().unwrap();
    let mut data_before = [0; 3];
    data.read(0, &mut data_before).unwrap();
    let mut mapped = open_mapped(PATH, CAPACITY).unwrap();
    assert!(matches!(
        open_mapped(PATH, CAPACITY),
        Err(flash::Error::Busy)
    ));
    let geometry = mapped.geometry();
    let pattern = vec![0x39; geometry.program_size as usize];
    mapped.erase(0, geometry.erase_size).unwrap();
    mapped.program(0, &pattern).unwrap();
    drop(mapped);
    let mut mapped = open_mapped(PATH, CAPACITY).unwrap();
    let mut observed = [0; 3];
    mapped.read(0, &mut observed).unwrap();
    assert_eq!(observed, [0x39; 3]);
    // Reopen the other partition so a cached read cannot hide overlap.
    drop(data);
    let mut data = flash::open().unwrap();
    data.read(0, &mut observed).unwrap();
    assert_eq!(observed, data_before);
    println!("MAPPED FLASH PASS");
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        #[cfg(target_os = "nuttx")]
        Some(
            command @ ("io" | "gpio-readback" | "gpio-loop" | "gpio-irq" | "pwm-loop" | "adc" | "adc-scan" | "adc-scan-values"),
        ) => {
            io::run(command, std::env::args().skip(2));
            return;
        }
        Some("mapped-flash") => {
            mapped_flash();
            return;
        }
        Some("cause") => {
            println!(
                "RESET CAUSE {:?}",
                boot::reset_cause().expect("reset cause")
            );
            return;
        }
        Some("flash-reset-write") => {
            flash_reset(true);
            return;
        }
        Some("flash-reset-check") => {
            flash_reset(false);
            return;
        }
        Some("expire") => {
            let _timer = watchdog::arm(Duration::from_secs(3)).expect("arm watchdog");
            println!("WATCHDOG EXPIRING");
            std::thread::sleep(Duration::from_secs(8));
            panic!("watchdog did not reset");
        }
        None => {}
        Some(_) => panic!("unknown peripheral qualification command"),
    }
    let mut rtc = rtc::open().expect("RTC");
    let reference = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let setting_started = Instant::now();
    rtc.set(reference).expect("set RTC");
    let setting_finished = Instant::now();
    let rtc_time = rtc.read().unwrap().unwrap();
    let system_started = Instant::now();
    let system_time = SystemTime::now();
    let system_finished = Instant::now();
    // Account for time spent waiting to execute each read. The RTC has
    // whole-second resolution, while monotonic elapsed time is independent
    // of the wall-clock adjustment above.
    for (observed, start, end) in [
        (rtc_time, setting_finished, system_started),
        (system_time, system_started, system_finished),
    ] {
        let earliest = reference
            + start
                .duration_since(setting_finished)
                .saturating_sub(Duration::from_secs(1));
        let latest = reference + end.duration_since(setting_started) + Duration::from_secs(1);
        assert!(
            (earliest..=latest).contains(&observed),
            "RTC reading outside elapsed-time bounds"
        );
    }
    assert_eq!(
        rtc.set(UNIX_EPOCH - Duration::from_secs(1)),
        Err(rtc::Error::InvalidTime)
    );
    assert_eq!(
        rtc.set(UNIX_EPOCH + Duration::from_secs(4_102_444_800)),
        Err(rtc::Error::InvalidTime)
    );
    println!("RTC PASS");

    let mut timer = watchdog::arm(Duration::from_secs(5)).expect("arm watchdog");
    assert!(matches!(
        watchdog::adopt(),
        Err(watchdog::DeviceError::Unsupported)
    ));
    assert!(matches!(
        watchdog::arm(Duration::from_secs(5)),
        Err(watchdog::DeviceError::Busy)
    ));
    timer.feed().expect("feed watchdog");
    timer.disarm().expect("disarm watchdog");
    assert_eq!(timer.feed(), Err(watchdog::DeviceError::InvalidState));
    println!("WATCHDOG PASS");

    let mut flash = flash::open().expect("open scratch partition");
    assert!(matches!(flash::open(), Err(flash::Error::Busy)));
    let geometry = flash.geometry();
    assert_eq!(geometry.capacity, 64 * 1024);
    assert!(geometry.program_size < geometry.erase_size);
    assert_eq!(
        flash.erase(1, geometry.erase_size),
        Err(flash::Error::Unaligned)
    );
    assert_eq!(
        flash.read(geometry.capacity, &mut [0]),
        Err(flash::Error::OutOfBounds)
    );
    flash.erase(0, 2 * geometry.erase_size).unwrap();
    let data = vec![0x5a; geometry.program_size as usize];
    let mut observed = [0; 3];
    // Prime the proxy's sector cache before programming and again before erasing.
    flash.read(1, &mut observed).unwrap();
    assert_eq!(observed, [0xff; 3]);
    flash.program(geometry.program_size, &data).unwrap();
    flash.program(0, &data).unwrap();
    // A write at the erase boundary must preserve the next program block.
    flash
        .read(geometry.program_size + 1, &mut observed)
        .unwrap();
    assert_eq!(observed, [0x5a; 3]);
    flash.program(geometry.erase_size, &data).unwrap();
    flash.read(1, &mut observed).unwrap();
    assert_eq!(observed, [0x5a; 3]);
    flash.erase(0, geometry.erase_size).unwrap();
    flash.read(1, &mut observed).unwrap();
    assert_eq!(observed, [0xff; 3]);
    flash.read(geometry.erase_size + 1, &mut observed).unwrap();
    assert_eq!(observed, [0x5a; 3]);
    drop(flash);
    let mut flash = flash::open().unwrap();
    flash.read(geometry.erase_size + 1, &mut observed).unwrap();
    assert_eq!(observed, [0x5a; 3]);
    flash
        .erase(geometry.erase_size, geometry.erase_size)
        .unwrap();
    println!("FLASH PASS");
}
