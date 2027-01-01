//! TLS adapter for a caller-connected collector socket.
use super::{Report, Reports};
use crate::logs::Stream as LogStream;
use std::fmt;
use std::io;
use std::net::TcpStream;
use std::time::{Duration, Instant};

const SESSION_LIFETIME: Duration = Duration::from_secs(3600);

/// A TLS cause or the original stream/publication error. Wrapping an error
/// does not allocate or discard an I/O error's native code and source chain.
#[derive(Debug)]
pub enum UploadError {
    /// TLS setup or peer authentication failed.
    Tls(tls::Error),
    /// Underlying collector transport I/O failed.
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

    /// Admit an ancillary frame only on an authenticated, idle stream.
    pub fn offer_frame<Sample: Report>(
        &mut self,
        reports: &mut Reports<Sample>,
        now: Instant,
        encode: impl FnOnce() -> io::Result<Option<Sample::Frame>>,
    ) -> io::Result<bool> {
        if !self.ready {
            return Ok(false);
        }
        reports.offer_frame(now, encode)
    }

    /// Advance the handshake or a due report without waiting for the socket.
    /// A true result means one complete summary or ancillary frame was written and flushed. False
    /// means the handshake, write or flush needs another turn, or no report is
    /// due. The snapshot closure runs only when a ready stream needs a report.
    ///
    /// Drive pending work from the caller's readiness or polling loop; the next
    /// report deadline alone does not describe pending TLS or write work. On an
    /// error, drop this upload, call [`Reports::reset_stream`], then reconnect
    /// under the caller's retry policy. The report allowance is not refreshed.
    pub fn service<Sample: Report>(
        &mut self,
        reports: &mut Reports<Sample>,
        now: Instant,
        snapshot: impl FnOnce() -> Sample,
    ) -> Result<bool, UploadError> {
        self.service_with_ingress(reports, now, snapshot)
            .map(|(sent, _)| sent)
    }

    /// Advance one turn and retain the ordinary frame-completion receipt.
    /// An input deadline is available only after an authenticated idle read
    /// stalled on actual ingress. The caller must also service report and
    /// transport fault deadlines and wake for link changes or locally queued
    /// output.
    pub fn service_with_ingress<Sample: Report>(
        &mut self,
        reports: &mut Reports<Sample>,
        now: Instant,
        snapshot: impl FnOnce() -> Sample,
    ) -> Result<(bool, Option<Instant>), UploadError> {
        if !self.establish()? {
            return Ok((false, None));
        }
        let input_deadline = if reports.in_flight() {
            None
        } else {
            self.check_ingress(now < reports.next_report())?
        };
        let sent = reports.service(&mut self.connection, now, snapshot)?;
        Ok((sent, input_deadline))
    }

    /// Advance the same pinned connection for a bounded record stream. The
    /// caller offers records to that stream only after authentication.
    pub fn service_logs<const N: usize>(
        &mut self,
        logs: &mut LogStream<N>,
        now: Instant,
    ) -> Result<(bool, Option<Instant>), UploadError> {
        let replacing = !self.ready;
        if !self.establish()? {
            return Ok((false, None));
        }
        if replacing {
            logs.restart_stream(now)?;
        }
        let input_deadline = if logs.in_flight() {
            None
        } else {
            self.check_ingress(true)?
        };
        let sent = logs.service(&mut self.connection, now)?;
        Ok((sent, input_deadline))
    }

    /// Replay a synchronized archive batch and wait for the gateway receipt.
    /// Connection admission and retry are shared with the live collector.
    #[cfg(feature = "persistent-logs")]
    pub fn service_replay(
        &mut self,
        replay: &mut crate::logs::persistent::Replay,
        now: Instant,
    ) -> Result<(bool, Option<Instant>), UploadError> {
        let replacing = !self.ready;
        if !self.establish()? {
            return Ok((false, None));
        }
        if replacing {
            replay.restart();
        }
        Ok((replay.service(&mut self.connection, now)?, None))
    }

    fn establish(&mut self) -> Result<bool, UploadError> {
        if !self.ready {
            if !self.connection.poll().map_err(UploadError::Tls)? {
                return Ok(false);
            }
            self.ready = true;
            log::info!("{} collector TLS online", self.product);
        }
        Ok(true)
    }

    fn check_ingress(&mut self, defer: bool) -> Result<Option<Instant>, UploadError> {
        // Detect a closed peer even if no frame is pending. Never interleave
        // another TLS operation with an incomplete write.
        match self.connection.read_step(&mut [0])? {
            tls::ReadStep::Bytes(0) => Err(io::Error::from(io::ErrorKind::UnexpectedEof).into()),
            tls::ReadStep::Bytes(_) => Err(io::Error::from(io::ErrorKind::InvalidData).into()),
            tls::ReadStep::AwaitInput { until } if defer => Ok(Some(until)),
            _ => Ok(None),
        }
    }
}
