//! Task-local diagnostic counters for the synchronous TLS SDK and socket writes.
use std::time::Instant;
use std::{cell::Cell, io};

#[derive(Clone, Copy, Default)]
pub struct Writes {
    pub sdk_calls: u64,
    pub sdk_us: u64,
    pub accepted_bytes: u64,
    pub socket_calls: u64,
    pub socket_us: u64,
    pub socket_bytes: u64,
}
thread_local! {
    static COUNTERS: Cell<Writes> = Cell::new(Writes::default());
}
pub fn take() -> Writes {
    COUNTERS.with(|c| c.replace(Writes::default()))
}
pub(crate) fn sdk(write: impl FnOnce() -> io::Result<usize>) -> io::Result<usize> {
    let start = Instant::now();
    let result = write();
    COUNTERS.with(|c| {
        let mut v = c.get();
        v.sdk_calls += 1;
        v.sdk_us += start.elapsed().as_micros() as u64;
        v.accepted_bytes += result.as_ref().copied().unwrap_or(0) as u64;
        c.set(v);
    });
    result
}
pub(crate) fn socket(write: impl FnOnce() -> io::Result<usize>) -> io::Result<usize> {
    let start = Instant::now();
    let result = write();
    COUNTERS.with(|c| {
        let mut v = c.get();
        v.socket_calls += 1;
        v.socket_us += start.elapsed().as_micros() as u64;
        v.socket_bytes += result.as_ref().copied().unwrap_or(0) as u64;
        c.set(v);
    });
    result
}
