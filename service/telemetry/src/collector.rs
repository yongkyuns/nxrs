//! Bounded summary and optional log delivery on a nonblocking stream.
//! The caller owns connecting, waiting, reconnecting and the next service turn.
use crate::{publication::Publisher, wire, Snapshot};
use std::io;
use std::time::{Duration, Instant};
use text::Text;

#[cfg(feature = "collector-tls")]
mod tls;
#[cfg(feature = "collector-tls")]
pub use tls::Upload;

/// Longest admitted summary interval.
pub const MAX_REPORT_INTERVAL: Duration = Duration::from_secs(86_400);
const WRITE_TIMEOUT: Duration = Duration::from_secs(3);

enum Sample {
    Summary(Snapshot),
    #[cfg(feature = "logs")]
    Logs {
        firmware: [u8; 32],
        dropped: u64,
        batch: logging::compact::Batch,
    },
}

enum Frame {
    Summary(Text<{ wire::CELLULAR_FRAME_BYTES }>),
    #[cfg(feature = "logs")]
    Logs(Text<{ wire::logs::FRAME_BYTES }>),
}

impl AsRef<[u8]> for Frame {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Summary(frame) => frame.bytes(),
            #[cfg(feature = "logs")]
            Self::Logs(frame) => frame.bytes(),
        }
    }
}

#[cfg(feature = "logs")]
struct PendingLogs {
    records: usize,
    dropped: u64,
}

/// One bounded frame and its reporting allowances, independent of the
/// transport lifecycle. Keep this value across failed connection attempts.
pub struct Reports {
    interval: Duration,
    next: Instant,
    publication: Publisher<Sample, Frame>,
    #[cfg(feature = "logs")]
    next_logs: Instant,
    #[cfg(feature = "logs")]
    lost_logs: u64,
    #[cfg(feature = "logs")]
    reported_dropped: u64,
    #[cfg(feature = "logs")]
    pending_logs: Option<PendingLogs>,
}

impl Reports {
    /// Start with one report due immediately. Zero, intervals longer than a day,
    /// and unrepresentable deadlines are rejected before the snapshot is read.
    pub fn new(interval: Duration, now: Instant) -> io::Result<Self> {
        if interval.is_zero()
            || interval > MAX_REPORT_INTERVAL
            || now.checked_add(interval).is_none()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "collector report interval must be greater than zero and at most one day",
            ));
        }
        Ok(Self {
            interval,
            next: now,
            publication: Publisher::default(),
            #[cfg(feature = "logs")]
            next_logs: now,
            #[cfg(feature = "logs")]
            lost_logs: 0,
            #[cfg(feature = "logs")]
            reported_dropped: 0,
            #[cfg(feature = "logs")]
            pending_logs: None,
        })
    }

    /// Retire a failed stream's partial frame without refreshing its allowance.
    /// Call only after discarding that stream; its accepted prefix is incomplete.
    pub fn reset_stream(&mut self) {
        self.publication.reset_stream();
        #[cfg(feature = "logs")]
        if let Some(pending) = self.pending_logs.take() {
            self.lost_logs = self.lost_logs.saturating_add(pending.records as u64);
        }
    }

    /// Earliest time at which a new summary may be sampled. Pending bytes can
    /// need earlier turns; the transport's readiness/wait belongs to the caller.
    pub fn next_report(&self) -> Instant {
        self.next
    }

    /// Whether a frame or its flush is still in progress on the current stream.
    pub fn in_flight(&self) -> bool {
        self.publication.in_flight()
    }

    /// Perform at most one write and one flush. Snapshot production runs only
    /// when a new report is due. Missed intervals do not accumulate a burst.
    /// The stream must be nonblocking; a frame expires after three seconds.
    /// On error discard the stream, then call `reset_stream` before replacement.
    /// Returns true only when a whole frame and its flush have completed.
    pub fn service(
        &mut self,
        output: &mut impl io::Write,
        now: Instant,
        snapshot: impl FnOnce() -> Snapshot,
    ) -> io::Result<bool> {
        self.offer_summary(now, snapshot);
        self.publish(output, now)
    }

    /// Share the summary stream with at most one compact log batch per reporting
    /// interval. A due summary always wins admission between frames. A partial
    /// frame, including its flush, finishes or expires before another is begun.
    ///
    /// `take` runs only on an idle, ready stream with a log allowance. Return
    /// `None` if the producer store is busy; that attempt still spends the
    /// allowance. An empty batch sends only a changed cumulative loss count.
    /// The caller supplies the exact firmware dictionary identity, not a source
    /// revision. Draining and encoding never perform I/O on a producer's lock.
    ///
    /// Interrupted log frames are discarded by `reset_stream`; their entire
    /// record count is added to subsequent envelopes. A completed write/flush
    /// is transport completion, not a collector acknowledgment.
    #[cfg(feature = "logs")]
    pub fn service_with_logs(
        &mut self,
        output: &mut impl io::Write,
        now: Instant,
        snapshot: impl FnOnce() -> Snapshot,
        firmware: [u8; 32],
        take: impl FnOnce() -> Option<logging::compact::Batch>,
    ) -> io::Result<bool> {
        if !self.offer_summary(now, snapshot)
            && !self.publication.in_flight()
            && now >= self.next_logs
        {
            self.next_logs = now + self.interval;
            if let Some(batch) = take() {
                let dropped = batch.dropped().saturating_add(self.lost_logs);
                if batch.records() != 0 || dropped != self.reported_dropped {
                    self.pending_logs = Some(PendingLogs {
                        records: batch.records(),
                        dropped,
                    });
                    self.publication.offer(Sample::Logs {
                        firmware,
                        dropped,
                        batch,
                    });
                }
            }
        }
        self.publish(output, now)
    }

    /// Records discarded after retiring interrupted log frames. Repeated
    /// resets are idempotent. Producer rejections are counted by the producer
    /// store and are added separately in the wire envelope.
    #[cfg(feature = "logs")]
    pub fn discarded_logs(&self) -> u64 {
        self.lost_logs
    }

    fn offer_summary(&mut self, now: Instant, snapshot: impl FnOnce() -> Snapshot) -> bool {
        if !self.publication.in_flight() && now >= self.next {
            // A failed or partial attempt spends this interval too. Replacing
            // the TLS stream does not refresh the allowance.
            self.next = now + self.interval;
            self.publication.offer(Sample::Summary(snapshot()));
            true
        } else {
            false
        }
    }

    fn publish(&mut self, output: &mut impl io::Write, now: Instant) -> io::Result<bool> {
        let complete = self
            .publication
            .service(output, now, now + WRITE_TIMEOUT, |sample| match sample {
                Sample::Summary(snapshot) => wire::cellular_frame(snapshot).map(Frame::Summary),
                #[cfg(feature = "logs")]
                Sample::Logs {
                    firmware,
                    dropped,
                    batch,
                } => wire::logs::frame(firmware, *dropped, batch.lengths(), batch.bytes())
                    .map(Frame::Logs),
            })?;
        #[cfg(feature = "logs")]
        if complete {
            if let Some(pending) = self.pending_logs.take() {
                self.reported_dropped = pending.dropped;
            }
        }
        Ok(complete)
    }
}
