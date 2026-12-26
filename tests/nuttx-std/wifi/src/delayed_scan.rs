//! Exercise two serial native scans, the first read deferred until results exist.

use std::ffi::{c_char, c_int};
use std::io;
use std::net::UdpSocket;
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn wifi_scan_check(fd: c_int, interface: *const c_char) -> c_int;
    fn wifi_scan_start(fd: c_int, interface: *const c_char) -> c_int;
    fn wifi_scan_read(
        fd: c_int,
        interface: *const c_char,
        buffer: *mut u8,
        capacity: usize,
        length: *mut usize,
    ) -> c_int;
}

fn result(code: c_int) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code))
    }
}

pub fn run() -> io::Result<()> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    let fd = socket.as_raw_fd();
    let interface = c"wlan0".as_ptr();
    let mut buffer = vec![0; 4096];

    // SAFETY: socket owns the live descriptor for both scans. The name and
    // buffer outlive each synchronous call. The helpers retain no pointers.
    unsafe { result(wifi_scan_check(fd, interface))? };
    let mut scan_read = |name| {
        let mut length = 0;
        let start = Instant::now();
        let code = unsafe {
            wifi_scan_read(
                fd,
                interface,
                buffer.as_mut_ptr(),
                buffer.len(),
                &mut length,
            )
        };
        println!(
            "WIFI_SCAN {name} {code} {length} {}",
            start.elapsed().as_micros()
        );
        result(code)
    };
    unsafe { result(wifi_scan_start(fd, interface))? };
    std::thread::sleep(Duration::from_secs(4));
    scan_read("deferred")?;
    unsafe { result(wifi_scan_start(fd, interface))? };
    let immediate = scan_read("immediate");
    if immediate.is_err() {
        // Drain the second scan before testing a fresh acquisition again.
        std::thread::sleep(Duration::from_secs(4));
        scan_read("drain")?;
    }
    immediate
}
