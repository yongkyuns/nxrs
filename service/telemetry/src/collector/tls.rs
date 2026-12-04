//! TLS adapter for a caller-connected collector socket.
use super::Reports;
use crate::Snapshot;
use std::fmt;
use std::io;
use std::net::TcpStream;
use std::time::{Duration, Instant};

const SESSION_LIFETIME: Duration = Duration::from_secs(3600);

/// A TLS cause or the original stream/publication error. Wrapping an error
/// does not allocate or discard an I/O error's native code and source chain.
#[derive(Debug)]
pub enum UploadError {
    Tls(tls::Error),
    Io(io::Error),
}

impl From<tls::Error> for UploadError {
    fn from(error: tls::Error) -> Self {
        Self::Tls(error)
    }
}

impl From<io::Error> for UploadError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl fmt::Display for UploadError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tls(error) => write!(output, "collector TLS: {error:?}"),
            Self::Io(error) => error.fmt(output),
        }
    }
}

impl std::error::Error for UploadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            // The TLS HAL's cause enum does not implement std::error::Error.
            Self::Tls(_) => None,
        }
    }
}

/// A pinned TLS session that borrows the caller's identity and owns its socket.
/// It creates no worker and performs no dialing, waiting or reconnects. Keep the
/// same [`Reports`] across replacement sessions to preserve its report cadence.
pub struct Upload<'a> {
    connection: tls::Connection<'a>,
    ready: bool,
    product: &'static str,
}

impl<'a> Upload<'a> {
    /// Take an already connected socket and begin a nonblocking TLS handshake.
    /// `pin` is the expected peer certificate's SHA-256 digest. Address selection
    /// and connection establishment belong to the caller.
    /// The caller keeps `identity` alive until this upload is dropped. The TLS
    /// session has a one-hour lifetime; `service` reports expiry as an error.
    /// `product` is a diagnostic label, not part of the collector wire format.
    pub fn open(
        identity: &'a tls::Identity,
        socket: TcpStream,
        pin: [u8; 32],
        product: &'static str,
    ) -> Result<Self, UploadError> {
        let connection = identity
            .connect_pinned(socket, pin, SESSION_LIFETIME)
            .map_err(UploadError::Tls)?;
        Ok(Self {
            connection,
            ready: false,
            product,
        })
    }

    /// Whether `service` has completed the authenticated TLS handshake.
    /// This reports observed readiness without probing current socket liveness.
    /// It is valid until `service` returns an error; discard the upload then.
    pub fn is_ready(&self) -> bool {
        self.ready
    }

    /// Admit a diagnostic chunk only after authentication. Its reader is
    /// called only if Reports can accept it without delaying a due summary.
    /// Read errors belong to the diagnostic source, not the TLS connection.
    pub fn offer_syslog(
        &mut self,
        reports: &mut Reports,
        now: Instant,
        sequence: u64,
        read: impl FnOnce(&mut [u8]) -> io::Result<usize>,
    ) -> io::Result<bool> {
        if !self.ready {
            return Ok(false);
        }
        reports.offer_syslog(now, sequence, read)
    }

    /// Advance the handshake or a due report without waiting for the socket.
    /// A true result means one complete summary or syslog frame was written and flushed. False
    /// means the handshake, write or flush needs another turn, or no report is
    /// due. The snapshot closure runs only when a ready stream needs a report.
    ///
    /// Drive pending work from the caller's readiness or polling loop; the next
    /// report deadline alone does not describe pending TLS or write work. On an
    /// error, drop this upload, call [`Reports::reset_stream`], then reconnect
    /// under the caller's retry policy. The report allowance is not refreshed.
    pub fn service(
        &mut self,
        reports: &mut Reports,
        now: Instant,
        snapshot: impl FnOnce() -> Snapshot,
    ) -> Result<bool, UploadError> {
        self.service_with_ingress(reports, now, snapshot)
            .map(|(sent, _)| sent)
    }

    /// Advance one turn and retain the ordinary frame-completion receipt.
    /// An input deadline is available only after an authenticated idle read
    /// stalled on actual ingress. The caller must also service report and
    /// transport fault deadlines and wake for link changes or locally queued
    /// output.
    pub fn service_with_ingress(
        &mut self,
        reports: &mut Reports,
        now: Instant,
        snapshot: impl FnOnce() -> Snapshot,
    ) -> Result<(bool, Option<Instant>), UploadError> {
        if !self.ready {
            if !self.connection.poll().map_err(UploadError::Tls)? {
                return Ok((false, None));
            }
            self.ready = true;
            log::info!("{} collector TLS online", self.product);
        }
        let mut input_deadline = None;
        if !reports.in_flight() {
            // Detect a closed peer even with no sample waiting. Finish any
            // pending write before invoking another TLS operation.
            match self.connection.read_step(&mut [0])? {
                tls::ReadStep::Bytes(0) => {
                    return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into())
                }
                tls::ReadStep::Bytes(_) => {
                    return Err(io::Error::from(io::ErrorKind::InvalidData).into())
                }
                tls::ReadStep::AwaitInput { until } if now < reports.next_report() => {
                    input_deadline = Some(until);
                }
                _ => {}
            }
        }
        let sent = reports.service(&mut self.connection, now, snapshot)?;
        Ok((sent, input_deadline))
    }
}
