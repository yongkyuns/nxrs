//! Single-source nxrs MJPEG ingest. This is a separate process, not the control API.
#![forbid(unsafe_code)]
pub mod av;
pub mod config;
pub mod metrics;
pub mod bootstrap;
mod control;
mod detections;
mod matroska;
mod video;
mod tls;
pub mod protocol;
pub mod runner;
pub mod update;
pub mod maintenance;

/// Fixed categories only: neither remote bytes nor credential-bearing argv enter logs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Configuration,
    Authentication,
    Io,
    Protocol,
    Frame,
    Stale,
    Timeout,
    Encoder,
    Cleanup,
    Stopped,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(_: std::io::Error) -> Self {
        Self::Io
    }
}
pub type Result<T> = std::result::Result<T, Error>;

/// Validate credentials without opening a source or starting an encoder.
pub fn check(config: &config::Config) -> Result<()> {
    config.validate()?;
    if config.bootstrap.is_some() { return bootstrap::check(config); }
    let _token = zeroize::Zeroizing::new(config.token()?);
    tls::Prepared::load(config)?;
    Ok(())
}
