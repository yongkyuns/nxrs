//! Standard Unix system logging shared by NuttX and desktop Unix.
use crate::syslog::Priority;
use std::io;

#[cfg(not(platform = "nuttx"))]
pub use crate::platform::unbound::syslog::{open, Reader};

#[cfg(not(platform = "nuttx"))]
pub fn prepare() -> io::Result<()> {
    Ok(())
}

/// Submit one bounded text message. Native syslog provides no delivery result.
#[allow(unsafe_code)]
pub fn write(priority: Priority, bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > crate::syslog::MAX_WRITE_LEN || bytes.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    if bytes.is_empty() {
        return Ok(());
    }
    let priority = match priority {
        Priority::Error => libc::LOG_ERR,
        Priority::Warning => libc::LOG_WARNING,
        Priority::Info => libc::LOG_INFO,
        Priority::Debug => libc::LOG_DEBUG,
    };
    // SAFETY: the fixed format's precision bounds the read to the live slice.
    // The native function consumes the arguments synchronously.
    unsafe {
        libc::syslog(
            libc::LOG_USER | priority,
            c"%.*s".as_ptr(),
            bytes.len() as libc::c_int,
            bytes.as_ptr().cast::<libc::c_char>(),
        );
    }
    Ok(())
}
