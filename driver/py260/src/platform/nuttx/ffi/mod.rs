use super::c_void;
unsafe extern "C" {
    fn py260_i2c_transfer(
        bus: *mut c_void,
        address: u8,
        write: *const u8,
        write_len: usize,
        read: *mut u8,
        read_len: usize,
    ) -> i32;
    fn py260_wait_ms(ms: u32) -> i32;
}

pub(super) fn transfer(bus: *mut c_void, address: u8, write: &[u8], read: &mut [u8]) -> i32 {
    // SAFETY: the registered native controller owns the bus and both
    // borrowed slices live through this synchronous message transfer.
    unsafe {
        py260_i2c_transfer(
            bus,
            address,
            write.as_ptr(),
            write.len(),
            read.as_mut_ptr(),
            read.len(),
        )
    }
}
pub(super) fn wait(ms: u32) -> i32 {
    // SAFETY: called in sensor initialization task context.
    unsafe { py260_wait_ms(ms) }
}
