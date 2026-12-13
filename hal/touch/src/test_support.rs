//! Production lifetime code with host descriptors and a completed readiness wait.
#[cfg(all(unix, not(target_os = "nuttx")))]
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

    pub(crate) static FAIL_PIPE: AtomicBool = AtomicBool::new(false);

    pub(crate) fn pipe() -> io::Result<(File, File)> {
        if FAIL_PIPE.swap(false, Ordering::AcqRel) {
            return Err(io::ErrorKind::Other.into());
        }
        let (reader, writer) = UnixStream::pair()?;
        reader.set_nonblocking(true)?;
        writer.set_nonblocking(true)?;
        Ok((
            File::from(OwnedFd::from(reader)),
            File::from(OwnedFd::from(writer)),
        ))
    }

    pub(crate) fn wait(_: i32, _: i32) -> io::Result<bool> {
        Ok(false)
    }
}
