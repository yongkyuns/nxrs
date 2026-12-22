unsafe extern "C" {
    // NuttX <nuttx/arch.h>, useconds_t is uint32_t in <sys/types.h>.
    fn up_udelay(microseconds: u32);
}

pub(super) fn delay_us(microseconds: u32) {
    // SAFETY: This synchronous OS function accepts a scalar duration.
    unsafe { up_udelay(microseconds) }
}
