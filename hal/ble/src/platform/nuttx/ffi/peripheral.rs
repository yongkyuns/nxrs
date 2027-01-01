use std::ffi::{c_uint, c_void};
use std::ptr::NonNull;

unsafe extern "C" {
    pub(super) static peripheral_max_connections: c_uint;
    pub(super) fn bt_conn_admission_pending() -> bool;
    pub(super) fn peripheral_register(uuids: *const u8, notifications: bool);
    pub(super) fn peripheral_start() -> i32;
    pub(super) fn peripheral_stop() -> i32;
    fn bt_conn_lookup_handle(handle: u16) -> *mut c_void;
    fn bt_conn_release(connection: *mut c_void);
    fn peripheral_notify(
        connection: *mut c_void,
        data: *const u8,
        count: usize,
        blocked: *mut u8,
    ) -> i32;
    fn bt_att_notify_capacity(connection: *mut c_void) -> usize;
    fn peripheral_transmit_idle(connection: *mut c_void) -> bool;
    fn peripheral_pressure(connection: *mut c_void, values: *mut i32);
    fn peripheral_disconnect(connection: *mut c_void);
    fn peripheral_interval(connection: *mut c_void) -> u16;
    fn peripheral_request_interval(
        connection: *mut c_void,
        min: u16,
        max: u16,
        latency: u16,
        timeout: u16,
    ) -> i32;
}

pub(super) struct Peer(NonNull<c_void>);

impl Peer {
    pub(super) fn lookup(handle: u16) -> Option<Self> {
        // The NuttX host retains the connection for the returned reference.
        NonNull::new(unsafe { bt_conn_lookup_handle(handle) }).map(Self)
    }

    pub(super) fn notify(&self, bytes: &[u8]) -> std::io::Result<(usize, u8)> {
        // The SDK copies a bounded prefix before returning.
        let mut blocked = 0;
        let sent = unsafe {
            peripheral_notify(self.0.as_ptr(), bytes.as_ptr(), bytes.len(), &mut blocked)
        };
        usize::try_from(sent)
            .map(|sent| (sent, blocked))
            .map_err(|_| std::io::ErrorKind::NotConnected.into())
    }

    pub(super) fn notification_capacity(&self) -> usize {
        unsafe { bt_att_notify_capacity(self.0.as_ptr()) }
    }

    pub(super) fn transmit_idle(&self) -> bool {
        unsafe { peripheral_transmit_idle(self.0.as_ptr()) }
    }

    pub(super) fn pressure(&self) -> [i32; 5] {
        let mut values = [0; 5];
        unsafe { peripheral_pressure(self.0.as_ptr(), values.as_mut_ptr()) };
        values
    }

    pub(super) fn interval(&self) -> u16 {
        unsafe { peripheral_interval(self.0.as_ptr()) }
    }

    pub(super) fn request_interval(&self, min: u16, max: u16, latency: u16, timeout: u16) -> i32 {
        unsafe { peripheral_request_interval(self.0.as_ptr(), min, max, latency, timeout) }
    }

    pub(super) fn disconnect(&self) {
        unsafe { peripheral_disconnect(self.0.as_ptr()) };
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        unsafe { bt_conn_release(self.0.as_ptr()) };
    }
}
