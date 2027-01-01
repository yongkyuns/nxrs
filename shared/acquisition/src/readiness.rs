//! Descriptor ownership and cancellation for the NuttX providers' native poll ABI.
use std::{
    fs::File,
    io::{self, Write},
    os::fd::{AsRawFd, RawFd},
    time::{Duration, Instant},
};

/// Owned wake pipe used to cancel a native readiness wait.
pub struct Cancel {
    /// Shared read endpoint borrowed by the acquisition poll.
    pub reader: std::sync::Arc<File>,
    writer: File,
}
impl Cancel {
    /// Create a cancellation pipe using the native pipe constructor.
    pub fn new(pipe: fn() -> io::Result<(File, File)>) -> io::Result<Self> {
        let (reader, writer) = pipe()?;
        Ok(Self {
            reader: std::sync::Arc::new(reader),
            writer,
        })
    }
}
impl crate::Wake for Cancel {
    fn wake(&self) -> io::Result<()> {
        match (&self.writer).write(&[1]) {
            Ok(1) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(()),
            Err(e) => Err(e),
            _ => Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "cancellation pipe",
            )),
        }
    }
}
/// Wait through interrupted native polls until device readiness, cancellation or a fatal error.
pub fn wait(
    device: &File,
    cancel: &File,
    native: fn(RawFd, RawFd) -> io::Result<bool>,
) -> io::Result<bool> {
    loop {
        match native(device.as_raw_fd(), cancel.as_raw_fd()) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}

/// Convert an absolute deadline to the native poll timeout. Round remaining
/// fractions of a millisecond up and clamp to the signed timeout range.
pub fn timeout_ms(deadline: Instant) -> i32 {
    duration_ms(deadline.saturating_duration_since(Instant::now()))
}

fn duration_ms(remaining: Duration) -> i32 {
    let seconds = remaining.as_secs();
    // Clamp before multiplying so the conversion uses only 32-bit arithmetic
    // after the range check, even on embedded targets.
    if seconds > u64::from(i32::MAX as u32 / 1_000) {
        return i32::MAX;
    }
    let milliseconds = seconds as u32 * 1_000 + remaining.subsec_nanos().div_ceil(1_000_000);
    milliseconds.min(i32::MAX as u32) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_timeout_rounds_up_and_saturates() {
        for (duration, expected) in [
            (Duration::ZERO, 0),
            (Duration::from_nanos(1), 1),
            (Duration::from_nanos(999_999), 1),
            (Duration::from_millis(1), 1),
            (Duration::new(1, 1), 1_001),
            (Duration::from_millis(i32::MAX as u64 - 1), i32::MAX - 1),
            (Duration::from_millis(i32::MAX as u64), i32::MAX),
            (Duration::from_millis(i32::MAX as u64 + 1), i32::MAX),
            (Duration::from_secs(i32::MAX as u64 / 1_000 + 1), i32::MAX),
            (Duration::MAX, i32::MAX),
        ] {
            assert_eq!(duration_ms(duration), expected);
        }
        assert_eq!(timeout_ms(Instant::now()), 0);
    }
}
