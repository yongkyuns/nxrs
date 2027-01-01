#![allow(unsafe_code)]
mod ffi;
use self::ffi::{tls_entropy_open_flags, tls_rng_admitted};
use crate::entropy;
#[cfg(test)]
pub(crate) use entropy::Source;

/// Open the configured native TLS identity with the selected entropy source.
pub fn open() -> Result<crate::Identity, crate::Error> {
    // SAFETY: a target-header constant; no hardware mutation or retained pointer.
    if !unsafe { tls_rng_admitted() } {
        return Err(crate::Error::Unsupported);
    }
    // SAFETY: O_NONBLOCK from the selected target's fcntl.h.
    let flags = unsafe { tls_entropy_open_flags() };
    crate::Identity::generate(entropy::Source::open("/dev/random", flags)?)
}

pub(crate) use crate::sdk::{tcp_begin, tcp_ready};
pub use crate::sdk::{Connection, Identity};

// Close directly. Calling shutdown disables the callback that reclaims queued
// TCP writes when the network device goes down.
pub(crate) use std::mem::drop as retire_tcp;
