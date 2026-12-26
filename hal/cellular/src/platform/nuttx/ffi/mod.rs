#![allow(unsafe_code)]

use std::ffi::{c_char, c_int};
use std::fs::{File, OpenOptions};
use std::io;
use std::net::Ipv4Addr;
use std::os::{
    fd::{AsRawFd, IntoRawFd},
    unix::fs::OpenOptionsExt,
};

pub fn open(path: &str) -> io::Result<File> {
    // SAFETY: this returns the target O_NONBLOCK constant and retains no data.
    let flag = unsafe { cellular_nonblock() };
    OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(flag)
        .open(path)
}

/// The standard File destructor cannot report a failed native close. Transfer
/// the descriptor once; NuttX invalidates it even if driver teardown fails.
pub fn close_file(file: File) -> io::Result<()> {
    // SAFETY: into_raw_fd transfers the single owned descriptor. Never retry
    // close on its numeric fd after failure, since it may have been reused.
    check(unsafe { close(file.into_raw_fd()) })
}

pub fn raw(uart: &File) -> io::Result<()> {
    // SAFETY: the descriptor stays valid during this synchronous ioctl.
    check(unsafe { cellular_raw(uart.as_raw_fd()) })
}

#[derive(Default)]
pub struct Readiness {
    pub uart_read: bool,
    pub uart_write: bool,
    pub tun_read: bool,
    pub tun_write: bool,
}

pub fn wait(
    uart: Option<&File>,
    tun: Option<&File>,
    stop: Option<&File>,
    interest: Readiness,
    ms: i32,
) -> io::Result<Readiness> {
    let fd = |file: Option<&File>| file.map_or(-1, AsRawFd::as_raw_fd);
    let requested = c_int::from(interest.uart_read)
        | c_int::from(interest.uart_write) << 1
        | c_int::from(interest.tun_read) << 2
        | c_int::from(interest.tun_write) << 3;
    // SAFETY: the descriptors remain borrowed until poll returns.
    let result = unsafe { cellular_poll(fd(uart), fd(tun), fd(stop), requested, ms) };
    if result < 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::Interrupted {
            Ok(Readiness::default())
        } else {
            Err(error)
        };
    }
    Ok(Readiness {
        uart_read: result & 1 != 0,
        uart_write: result & 2 != 0,
        tun_read: result & 4 != 0,
        tun_write: result & 8 != 0,
    })
}

pub struct Interface([c_char; 16]);

impl Interface {
    pub fn create(tun: &File) -> io::Result<Self> {
        let mut name = [0; 16];
        // SAFETY: IFNAMSIZ is checked by the target and all storage is writable.
        check(unsafe { cellular_tun(tun.as_raw_fd(), name.as_mut_ptr()) })?;
        Ok(Self(name))
    }

    pub fn index(&self) -> Option<core::num::NonZeroU32> {
        // SAFETY: Interface owns the terminated name throughout the lookup.
        core::num::NonZeroU32::new(unsafe { cellular_interface_index(self.0.as_ptr()) })
    }

    pub fn bring_up(&self, address: Ipv4Addr, gateway: Ipv4Addr) -> io::Result<()> {
        let name = self.0.as_ptr();
        // SAFETY: the kernel supplied the terminated interface name. Each call
        // borrows exactly four IPv4 bytes for the duration of the call.
        unsafe {
            check(cellular_addr(name, address.octets().as_ptr()))?;
            check(cellular_gateway(name, gateway.octets().as_ptr()))?;
            check(cellular_mask(name, [255; 4].as_ptr()))?;
            check(cellular_up(name))
        }
    }
}

fn check(result: c_int) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

unsafe extern "C" {
    fn close(fd: c_int) -> c_int;
    fn cellular_nonblock() -> c_int;
    fn cellular_raw(fd: c_int) -> c_int;
    fn cellular_poll(uart: c_int, tun: c_int, stop: c_int, interest: c_int, ms: c_int) -> c_int;
    fn cellular_interface_index(name: *const c_char) -> u32;
    fn cellular_tun(fd: c_int, name: *mut c_char) -> c_int;
    fn cellular_addr(name: *const c_char, addr: *const u8) -> c_int;
    fn cellular_gateway(name: *const c_char, addr: *const u8) -> c_int;
    fn cellular_mask(name: *const c_char, addr: *const u8) -> c_int;
    fn cellular_up(name: *const c_char) -> c_int;
}
