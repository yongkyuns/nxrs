//! Task-local diagnostic counters for the synchronous TLS SDK and socket writes.
use std::cell::Cell;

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
    pub(crate) static COUNTERS: Cell<Writes> = Cell::new(Writes::default());
}
pub fn take() -> Writes {
    COUNTERS.with(|c| c.replace(Writes::default()))
}

// The qualification executable owns the modeled, bounded entropy descriptor.
// Normal products use tls::open and the platform's hardware admission.
#[cfg(platform = "nuttx")]
#[doc(hidden)]
pub fn identity_with_fixture_entropy(file: std::fs::File) -> Result<crate::Identity, crate::Error> {
    crate::Identity::generate(crate::entropy::Source::fixture(file))
}
