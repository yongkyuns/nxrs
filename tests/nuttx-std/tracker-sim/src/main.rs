use cellular::{Error, Session, Status};
use std::{
    io,
    net::UdpSocket,
    time::{Duration, Instant},
};

use battery::Device as _;
use display::{Device as _, Display as _};
use gnss::{Device as _, Session as _};
use imu::{Device as _, Session as _};
use settings::Store as _;
use touch::{Device as _, Session as _};

unsafe extern "C" {
    fn tracker_sim_devices() -> i32;
    fn tracker_sim_touch();
    fn tracker_sim_pixel() -> u16;
    fn tracker_sim_poll_direction() -> i32;
}

fn error(value: impl std::fmt::Debug) -> io::Error {
    io::Error::other(format!("{value:?}"))
}

fn devices() -> io::Result<()> {
    // SAFETY: the fixture registers its static models exactly once at startup.
    assert_eq!(unsafe { tracker_sim_devices() }, 0);
    println!("TRACKER_DEVICE registered");
    let status = device::battery::primary_battery()
        .status()
        .map_err(error)?;
    assert!(status.external_power);
    assert!(matches!(
        status.battery,
        battery::BatteryPresence::Present(battery) if battery.percent == Some(73)
    ));

    println!("TRACKER_DEVICE battery");
    let mut panel = device::display::primary_display().open().map_err(error)?;
    panel
        .draw(
            display::Rect {
                x: 12,
                y: 34,
                size: display::Size {
                    width: 1,
                    height: 1,
                },
            },
            &[0xf81f],
        )
        .map_err(error)?;
    // SAFETY: the draw finished synchronously and the fixture owns the model.
    assert_eq!(unsafe { tracker_sim_pixel() }, 0xf81f);
    drop(panel);

    println!("TRACKER_DEVICE display");
    settings::open()
        .map_err(error)?
        .set("sim.alpha", b"tracker")
        .map_err(error)?;
    let mut stored = [0; 7];
    assert_eq!(
        settings::open()
            .map_err(error)?
            .get("sim.alpha", &mut stored)
            .map_err(error)?,
        Some(7)
    );
    assert_eq!(&stored, b"tracker");

    println!("TRACKER_DEVICE settings");
    let touch_device = device::touch::primary_touch();
    assert_eq!(touch_device.id(), "touch");
    assert!(std::ptr::eq(touch_device, device::touch::touch()));
    assert!(std::ptr::eq(touch_device, device::touch::front()));
    let (send_touch, recv_touch) = std::sync::mpsc::sync_channel(4);
    let mut touchscreen = touch_device
        .open(move |event| {
            let _ = send_touch.try_send(event);
            true
        })
        .map_err(error)?;
    assert!(matches!(touch::open(|_| true), Err(touch::Error::Busy)));
    assert!(matches!(
        device::touch::front().open(|_| true),
        Err(touch::Error::Busy)
    ));
    // SAFETY: the fixture sets simulated touch input under its I2C lock.
    unsafe { tracker_sim_touch() };
    let start = Instant::now();
    loop {
        if let touch::Event::Pressed(point) = recv_touch
            .recv_timeout(Duration::from_secs(2))
            .map_err(error)?
        {
            assert_eq!(point, touch::Point { x: 87, y: 112 });
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(2));
    }
    touchscreen.request_stop().map_err(error)?;
    touchscreen.join().map_err(error)?;
    // The joined Session can remain alive while the default route reacquires.
    let mut reopened = touch::open(|_| true).map_err(error)?;
    assert!(matches!(
        touch_device.open(|_| true),
        Err(touch::Error::Busy)
    ));
    reopened.join().map_err(error)?;

    println!("TRACKER_DEVICE touch");
    let (first_tx, first_rx) = std::sync::mpsc::sync_channel(2);
    let (second_tx, second_rx) = std::sync::mpsc::sync_channel(2);
    let mut first = device::imu()
        .open_default(events(first_tx))
        .map_err(error)?;
    let mut second = device::imu::secondary()
        .open_default(events(second_tx))
        .map_err(error)?;
    for (receiver, positive) in [(first_rx, false), (second_rx, true)] {
        match receiver
            .recv_timeout(Duration::from_secs(2))
            .map_err(error)?
        {
            imu::Event::Sample(sample) => {
                assert_eq!(sample.accel_mps2[0].is_sign_positive(), positive)
            }
            event => return Err(error(event)),
        }
    }
    first.request_stop().map_err(error)?;
    second.request_stop().map_err(error)?;
    first.join().map_err(error)?;
    second.join().map_err(error)?;

    println!("TRACKER_DEVICE imus");
    gnss_fix(false)?;
    println!("TRACKER_DEVICES PASS");
    Ok(())
}

fn gnss_fix(qualify_jitter: bool) -> io::Result<()> {
    let (fix_tx, fix_rx) = std::sync::mpsc::sync_channel(4);
    let mut gnss = device::gnss::primary_gnss()
        .open(events(fix_tx))
        .map_err(error)?;
    println!("TRACKER_GNSS_READY");
    match fix_rx.recv_timeout(Duration::from_secs(4)).map_err(error)? {
        gnss::Event::Time(time) => {
            assert_eq!((time.unix_seconds, time.nanoseconds), (1_767_225_601, 0));
        }
        event => return Err(error(event)),
    }
    match fix_rx.recv_timeout(Duration::from_secs(4)).map_err(error)? {
        gnss::Event::Fix(fix) => assert!((fix.latitude_deg - 48.1173).abs() < 1e-5),
        event => return Err(error(event)),
    }
    if qualify_jitter {
        // Exercise timing variation in guest time. A duplicate fix, conflicting
        // no-fix for that epoch and a corrupt frame must not terminate the stream.
        std::thread::sleep(Duration::from_millis(1_400));
        println!("TRACKER_GNSS_JITTER 1");
        assert_eq!(
            fix_rx.recv_timeout(Duration::from_secs(3)).map_err(error)?,
            gnss::Event::InvalidFrame
        );
        assert_eq!(
            fix_rx.recv_timeout(Duration::from_secs(3)).map_err(error)?,
            gnss::Event::NoFix
        );
        std::thread::sleep(Duration::from_secs(2));
        println!("TRACKER_GNSS_JITTER 2");
        match fix_rx.recv_timeout(Duration::from_secs(3)).map_err(error)? {
            gnss::Event::Fix(fix) => {
                assert_eq!(fix.sequence, 2);
                assert!((fix.latitude_deg - 48.1173).abs() < 1e-5);
            }
            event => return Err(error(event)),
        }
        println!("TRACKER_GNSS_JITTER PASS");
    }
    // The peer deliberately stops sending reports while keeping its UART open.
    // It remains available for restore/readback commands after the fault.
    assert_eq!(fix_rx.recv_timeout(Duration::from_secs(8)).map_err(error)?,
        gnss::Event::Failed(gnss::DeviceError::ReportTimeout));
    assert_eq!(gnss.join(), Err(gnss::DeviceError::ReportTimeout));
    let mut reopened = device::gnss::primary_gnss().open(|_| Ok(())).map_err(error)?;
    reopened.request_stop().map_err(error)?;
    reopened.join().map_err(error)?;
    println!("TRACKER_GNSS_PROGRESS_TIMEOUT");
    Ok(())
}

fn gnss_readiness() -> io::Result<()> {
    // SAFETY: the witness owns and closes its private FIFO.
    assert_eq!(unsafe { tracker_sim_poll_direction() }, 0);
    let start = Instant::now();
    assert!(matches!(
        device::gnss::primary_gnss().open(|_| Ok(())),
        Err(gnss::DeviceError::Timeout)
    ));
    let elapsed_ms = start.elapsed().as_millis();
    assert!((1_000..2_000).contains(&elapsed_ms), "{elapsed_ms} ms");
    println!("TRACKER_GNSS_TIMEOUT {elapsed_ms} ms");
    gnss_fix(true)?;
    println!("TRACKER_GNSS_READINESS PASS");
    Ok(())
}

fn events<E: Send>(
    tx: std::sync::mpsc::SyncSender<E>,
) -> impl FnMut(E) -> messaging::DeliveryResult<E> + Send {
    move |event| match tx.try_send(event) {
        Ok(()) => Ok(()),
        Err(std::sync::mpsc::TrySendError::Full(event)) => Err(messaging::Rejected {
            value: event,
            error: messaging::DeliveryError::Full,
        }),
        Err(std::sync::mpsc::TrySendError::Disconnected(event)) => Err(messaging::Rejected {
            value: event,
            error: messaging::DeliveryError::Closed,
        }),
    }
}

fn wait_for(link: &impl Session, expected: Status) -> io::Result<()> {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let actual = link.status();
        if actual == expected {
            return Ok(());
        }
        if matches!(actual, Status::Failed(_) | Status::Stopped) || Instant::now() >= until {
            return Err(io::Error::other(format!(
                "cellular status {actual:?}, expected {expected:?}"
            )));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn main() -> io::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("gnss-readiness") => return gnss_readiness(),
        Some("modem-cancel") => {
            let mut link = cellular::connect("nxrs.test").map_err(io::Error::other)?;
            // The first AT has timed out; cancellation arrives during the
            // pre-escape guard. The peer checks retirement without a dial.
            std::thread::sleep(Duration::from_millis(2500));
            link.stop().map_err(io::Error::other)?;
            assert_eq!(link.status(), Status::Stopped);
            println!("CELLULAR RECOVERY CANCEL PASS");
            return Ok(());
        }
        _ => {}
    }
    let start = Instant::now();
    std::thread::sleep(Duration::from_secs(10));
    assert!(start.elapsed() >= Duration::from_secs(10));
    println!("CELLULAR_CLOCK {}", start.elapsed().as_millis());
    devices()?;
    // The retained external modem ignores its first escape. A failed
    // startup probe must allow another session to attempt recovery.
    let mut unavailable = cellular::connect("nxrs.test").map_err(io::Error::other)?;
    wait_for(&unavailable, Status::Failed(Error::Timeout))?;
    assert_eq!(unavailable.stop(), Err(Error::Timeout));
    println!("CELLULAR RETAINED RECOVERY TIMEOUT PASS");

    let mut rejected = cellular::connect("nxrs.test").map_err(io::Error::other)?;
    wait_for(&rejected, Status::Failed(Error::Rejected))?;
    assert_eq!(rejected.stop(), Err(Error::Rejected));
    assert_eq!(rejected.status(), Status::Failed(Error::Rejected));
    println!("CELLULAR REJECTED PASS");

    for cycle in 1..=2 {
        let mut link = cellular::connect("nxrs.test").map_err(io::Error::other)?;
        assert!(matches!(cellular::connect("nxrs.test"), Err(Error::Busy)));
        wait_for(
            &link,
            Status::Online {
                address: std::net::Ipv4Addr::new(192, 0, 2, 2),
            },
        )?;
        let packet = [b'n', b'x', b'r', b's', cycle];
        let udp = UdpSocket::bind((std::net::Ipv4Addr::UNSPECIFIED, 0))?;
        udp.set_read_timeout(Some(Duration::from_secs(3)))?;
        udp.send_to(&packet, (std::net::Ipv4Addr::new(192, 0, 2, 1), 9090))?;
        let mut returned = [0; 16];
        let (len, source) = udp.recv_from(&mut returned)?;
        assert_eq!(&returned[..len], &packet);
        assert_eq!(source.to_string(), "192.0.2.1:9090");
        println!("CELLULAR_UDP {cycle} PASS");
        if cycle == 1 {
            // The host PPP peer terminates the established link at this point.
            wait_for(&link, Status::Failed(Error::LinkLost))?;
            assert_eq!(link.stop(), Err(Error::LinkLost));
            assert_eq!(link.status(), Status::Failed(Error::LinkLost));
            println!("CELLULAR LINK LOST PASS");
        } else {
            link.stop().map_err(io::Error::other)?;
            assert_eq!(link.status(), Status::Stopped);
        }
    }
    Ok(())
}
