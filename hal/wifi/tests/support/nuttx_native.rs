//! Exercise the real NuttX station owner with a scripted native interface.
use super::*;
use core::ffi::{c_char, c_void};
use std::sync::Mutex;

#[derive(Default)]
struct Interface {
    associated: bool,
    ssid: Vec<u8>,
    address: u32,
    disconnects: usize,
    joins: usize,
    dhcp_requests: usize,
    fail_disconnect: bool,
}

static INTERFACE: Mutex<Option<Interface>> = Mutex::new(None);

fn iface<T>(f: impl FnOnce(&mut Interface) -> T) -> T {
    f(INTERFACE.lock().unwrap().as_mut().unwrap())
}

fn station(exclusive: bool) -> Native {
    Native {
        socket: UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap(),
        interface: CString::new("fixture").unwrap(),
        exclusive_station: exclusive,
        owns_address: false,
        lease_until: None,
        scan_buffer: Vec::new(),
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn wifi_station_link(_: c_int, _: *const c_char, state: *mut u32) -> c_int {
    unsafe { *state = u32::from(iface(|s| s.associated)) };
    0
}
#[unsafe(no_mangle)]
extern "C" fn wifi_station_disconnect(_: c_int, _: *const c_char) -> c_int {
    iface(|s| {
        s.disconnects += 1;
        if s.fail_disconnect {
            return 5;
        }
        s.associated = false;
        0
    })
}
#[unsafe(no_mangle)]
extern "C" fn wifi_station_address(_: *const c_char, field: u32, value: u32) -> c_int {
    if field == 0 {
        iface(|s| s.address = value);
    }
    0
}
#[unsafe(no_mangle)]
extern "C" fn wifi_station_infra(_: c_int, _: *const c_char) -> c_int {
    assert!(!iface(|s| s.associated));
    0
}
#[unsafe(no_mangle)]
extern "C" fn wifi_station_wpa(_: c_int, _: *const c_char, _: c_int) -> c_int {
    0
}
#[unsafe(no_mangle)]
extern "C" fn wifi_station_cipher(_: c_int, _: *const c_char, _: c_int) -> c_int {
    0
}
#[unsafe(no_mangle)]
extern "C" fn wifi_station_key(_: c_int, _: *const c_char, _: *const u8, _: usize) -> c_int {
    0
}
#[unsafe(no_mangle)]
unsafe extern "C" fn wifi_station_ssid(
    _: c_int,
    _: *const c_char,
    ssid: *const u8,
    len: usize,
) -> c_int {
    iface(|s| {
        assert!(!s.associated);
        s.ssid = unsafe { core::slice::from_raw_parts(ssid, len) }.to_vec();
        s.associated = true;
        s.joins += 1;
    });
    0
}
#[unsafe(no_mangle)]
unsafe extern "C" fn wifi_station_mac(_: *const c_char, mac: *mut u8) -> c_int {
    unsafe { core::ptr::copy_nonoverlapping([2, 0, 0, 0, 0, 1].as_ptr(), mac, 6) };
    0
}
#[unsafe(no_mangle)]
unsafe extern "C" fn wifi_dhcp_open(
    _: *const c_char,
    _: *const u8,
    client: *mut *mut c_void,
) -> c_int {
    unsafe { *client = core::ptr::NonNull::<u8>::dangling().as_ptr().cast() };
    0
}
#[unsafe(no_mangle)]
unsafe extern "C" fn wifi_dhcp_request(_: *mut c_void, lease: *mut station::Lease) -> c_int {
    iface(|s| {
        assert!(s.associated);
        assert_eq!(s.address, 0);
        s.dhcp_requests += 1;
    });
    unsafe {
        *lease = station::Lease {
            address: 0x0a000001,
            netmask: 0xffffff00,
            router: 0x0a0000fe,
            seconds: 30,
        }
    };
    0
}
#[unsafe(no_mangle)]
extern "C" fn wifi_dhcp_close(_: *mut c_void) {}

#[test]
fn retained_association_can_only_be_replaced_by_a_new_exclusive_owner() {
    for ssid in [b"original".as_slice(), b"replacement".as_slice()] {
        *INTERFACE.lock().unwrap() = Some(Interface::default());
        let mut original = station(true);
        original
            .connect(&Ssid::new(b"original").unwrap(), &Credentials::Open)
            .unwrap();
        assert_eq!(original.link(), Ok(LinkState::Addressed));
        // An already-addressed owner still needs an explicit Disconnect.
        assert_eq!(
            original.connect(&Ssid::new(ssid).unwrap(), &Credentials::Open),
            Err(Error::Busy)
        );
        // Both explicit retirement and abandonment release the DHCP address
        // while preserving the associated link.
        if ssid == b"original" {
            original.close().unwrap();
        }
        drop(original);
        iface(|s| {
            assert!(s.associated && s.address == 0);
            assert_eq!((s.disconnects, s.joins, s.dhcp_requests), (0, 1, 1));
        });

        let mut shared = station(false);
        assert_eq!(shared.link(), Ok(LinkState::Associated));
        assert_eq!(
            shared.connect(&Ssid::new(ssid).unwrap(), &Credentials::Open),
            Err(Error::Busy)
        );
        drop(shared);
        iface(|s| assert_eq!((s.disconnects, s.joins, s.dhcp_requests), (0, 1, 1)));

        let mut exclusive = station(true);
        iface(|s| s.fail_disconnect = true);
        assert_eq!(
            exclusive.connect(&Ssid::new(ssid).unwrap(), &Credentials::Open),
            Err(Error::Io)
        );
        iface(|s| {
            assert!(s.associated && s.address == 0);
            assert_eq!((s.disconnects, s.joins, s.dhcp_requests), (1, 1, 1));
            s.fail_disconnect = false;
        });
        exclusive.close().unwrap();
        drop(exclusive);
        let mut exclusive = station(true);
        exclusive
            .connect(&Ssid::new(ssid).unwrap(), &Credentials::Open)
            .unwrap();
        iface(|s| {
            assert_eq!(s.ssid, ssid);
            assert_eq!((s.disconnects, s.joins, s.dhcp_requests), (2, 2, 2));
        });
        assert_eq!(exclusive.link(), Ok(LinkState::Addressed));
        exclusive.disconnect().unwrap();
        assert_eq!(exclusive.link(), Ok(LinkState::Disconnected));
    }
}
