//! Exercise the production owner with host descriptors and private native controls.
#[cfg(all(unix, not(target_os = "nuttx")))]
#[allow(dead_code)]
#[path = "platform/nuttx/mod.rs"]
mod provider;

#[cfg(all(unix, not(target_os = "nuttx")))]
pub(crate) mod events {
    use std::{
        fs::File,
        io,
        os::{fd::OwnedFd, unix::net::UnixStream},
        sync::atomic::{AtomicBool, Ordering},
    };

    #[allow(dead_code)]
    pub(crate) enum Readiness {
        Device,
        Timeout,
        Cancelled,
    }

    pub(crate) fn pipe() -> io::Result<(File, File)> {
        let (reader, writer) = UnixStream::pair()?;
        Ok((
            File::from(OwnedFd::from(reader)),
            File::from(OwnedFd::from(writer)),
        ))
    }

    static READY: AtomicBool = AtomicBool::new(false);

    pub(crate) fn ready_once() {
        READY.store(true, Ordering::Release);
    }

    pub(crate) fn poll(_: i32, _: Option<i32>, _: i32) -> io::Result<Readiness> {
        Ok(if READY.swap(false, Ordering::AcqRel) {
            Readiness::Device
        } else {
            Readiness::Cancelled
        })
    }
}
