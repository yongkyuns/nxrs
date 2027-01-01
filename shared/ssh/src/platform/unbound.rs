use std::io;

/// Placeholder SSH owner for a platform with no selected native service.
pub struct Session;

/// Start the selected maintenance service; returns `None` when unconfigured.
pub fn start() -> io::Result<Option<Session>> {
    Ok(None)
}

impl Session {
    /// Wait for listener readiness; returns `NotConnected` on an unbound session.
    pub fn wait_ready(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::NotConnected.into())
    }

    /// Whether the native service is already retired.
    pub fn is_retired(&self) -> bool {
        true
    }

    /// Request child process retirement.
    pub fn request_stop(&mut self) {}

    /// Finish retirement of the native service.
    pub fn stop(&mut self) -> io::Result<()> {
        Ok(())
    }
}
