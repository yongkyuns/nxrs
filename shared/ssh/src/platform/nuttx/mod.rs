use std::{
    fs, io,
    net::Ipv4Addr,
    sync::atomic::{AtomicI32, Ordering},
    thread,
    time::{Duration, Instant},
};

#[allow(unsafe_code)]
mod ffi;

const READY_TIMEOUT: Duration = Duration::from_secs(10);
const STOP_TIMEOUT: Duration = Duration::from_secs(10);
const CHECK_INTERVAL: Duration = Duration::from_millis(10);

// One managed child. A positive PID records a dropped session until a
// later start can prove that child exited. No lock or allocated owner slot.
const AVAILABLE: i32 = 0;
const ACTIVE: i32 = -1;
static OWNER: AtomicI32 = AtomicI32::new(AVAILABLE);

/// Owns a native SSH maintenance child and tracks listener readiness and retirement.
pub struct Session {
    pid: Option<i32>,
    stopping: bool,
    failed_exit: bool,
}

/// No credential files means SSH stays off. The native service validates
/// their contents before binding the listener. The returned child may still
/// be starting; call `wait_ready` to confirm its listener.
pub fn start() -> io::Result<Option<Session>> {
    let previous = OWNER.swap(ACTIVE, Ordering::AcqRel);
    if previous == ACTIVE {
        return Err(io::ErrorKind::WouldBlock.into());
    }
    if previous > 0 {
        let reaped = ffi::reaped(previous);
        if !matches!(&reaped, Ok(Some(_))) {
            OWNER.store(previous, Ordering::Release);
            reaped?;
            return Err(io::ErrorKind::WouldBlock.into());
        }
    }
    let session = spawn();
    if !matches!(&session, Ok(Some(_))) {
        OWNER.store(AVAILABLE, Ordering::Release);
    }
    session
}

fn spawn() -> io::Result<Option<Session>> {
    for path in ffi::credential_paths() {
        match fs::metadata(path) {
            Ok(m) if m.is_file() && m.len() != 0 => {}
            Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    let address = ffi::bind_address()
        .parse::<Ipv4Addr>()
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    if address.is_unspecified() || address.is_multicast() || address.is_broadcast() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let pid = ffi::spawn()?;
    if pid <= 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Some(Session {
        pid: Some(pid),
        stopping: false,
        failed_exit: false,
    }))
}

impl Session {
    /// Wait for the native child to listen or report a startup deadline or failure.
    pub fn wait_ready(&mut self) -> io::Result<()> {
        self.wait_ready_until(Instant::now() + READY_TIMEOUT)
    }

    fn wait_ready_until(&mut self, until: Instant) -> io::Result<()> {
        if self.stopping {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let pid = self.pid.ok_or(io::ErrorKind::NotConnected)?;
        loop {
            if self.reap(pid)?.is_some() {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            if ffi::ready(pid) {
                return Ok(());
            }
            pause(until)?;
        }
    }

    /// Whether the native child has acknowledged exit through waitpid.
    pub fn is_retired(&self) -> bool {
        self.pid.is_none()
    }

    /// Request cancellation even if the child has not registered yet.
    pub fn request_stop(&mut self) {
        if !self.stopping {
            self.stopping = true;
            if let Some(pid) = self.pid {
                ffi::request_stop(pid);
            }
        }
    }

    /// Wait up to ten seconds for the native child to exit. A timeout or
    /// reap error keeps the session available for a later stop attempt.
    pub fn stop(&mut self) -> io::Result<()> {
        self.stop_until(Instant::now() + STOP_TIMEOUT)
    }

    fn stop_until(&mut self, until: Instant) -> io::Result<()> {
        if let Some(pid) = self.pid {
            if self.reap(pid)?.is_none() {
                self.request_stop();
                loop {
                    if self.reap(pid)?.is_some() {
                        break;
                    }
                    pause(until)?;
                }
            }
        }
        if self.failed_exit {
            Err(io::ErrorKind::ConnectionAborted.into())
        } else {
            Ok(())
        }
    }

    fn reap(&mut self, pid: i32) -> io::Result<Option<bool>> {
        let result = ffi::reaped(pid)?;
        if let Some(success) = result {
            self.failed_exit = !success;
            self.pid = None;
            OWNER.store(AVAILABLE, Ordering::Release);
        }
        Ok(result)
    }
}

fn pause(until: Instant) -> io::Result<()> {
    let remaining = until.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    thread::sleep(remaining.min(CHECK_INTERVAL));
    Ok(())
}

impl Drop for Session {
    fn drop(&mut self) {
        self.request_stop();
        if let Some(pid) = self.pid {
            OWNER.store(pid, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests;
