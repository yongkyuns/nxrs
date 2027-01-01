//! Latest-value publication over a nonblocking byte stream.
use std::io::{self, Write};
use std::time::Instant;

struct Pending<Frame> {
    frame: Frame,
    sent: usize,
    deadline: Instant,
}

/// Retains one in-flight frame and one waiting sample. A newer sample replaces
/// the waiting sample. Partial writes retain the same bytes until completion.
pub struct Publisher<Sample, Frame> {
    latest: Option<Sample>,
    pending: Option<Pending<Frame>>,
}

impl<Sample, Frame> Default for Publisher<Sample, Frame> {
    fn default() -> Self {
        Self {
            latest: None,
            pending: None,
        }
    }
}

impl<Sample, Frame: AsRef<[u8]>> Publisher<Sample, Frame> {
    /// Replace the waiting sample while preserving any in-flight encoded frame.
    pub fn offer(&mut self, sample: Sample) {
        self.latest = Some(sample);
    }

    /// Whether both the in-flight frame and waiting sample slots are empty.
    pub fn is_idle(&self) -> bool {
        self.pending.is_none() && self.latest.is_none()
    }

    /// Whether an encoded frame is retained for delivery.
    pub fn in_flight(&self) -> bool {
        self.pending.is_some()
    }

    /// Admit an already encoded ancillary frame only when no sample or frame
    /// is waiting. The producer is not called under backpressure. This reuses
    /// the normal immutable pending frame; it adds no queue or retained buffer.
    pub fn try_frame(
        &mut self,
        deadline: Instant,
        build: impl FnOnce() -> io::Result<Option<Frame>>,
    ) -> io::Result<bool> {
        if !self.is_idle() {
            return Ok(false);
        }
        let Some(frame) = build()? else {
            return Ok(false);
        };
        self.pending = Some(Pending {
            frame,
            sent: 0,
            deadline,
        });
        Ok(true)
    }

    /// Drop the interrupted frame after retiring the stream. Keep any newer
    /// sample waiting for the replacement connection.
    pub fn reset_stream(&mut self) {
        self.pending = None;
    }

    /// Retry the complete immutable frame on a replacement connection. The
    /// caller uses this only for sequenced records whose peer can recognize
    /// a repeated frame; a successful flush still spends the frame.
    pub(crate) fn restart_stream(&mut self, deadline: Instant) {
        if let Some(pending) = &mut self.pending {
            pending.sent = 0;
            pending.deadline = deadline;
        }
    }

    /// Attempt at most one write and one flush. The deadline is captured when
    /// a sample becomes a frame. A hard error requires replacing the stream.
    pub fn service(
        &mut self,
        output: &mut impl Write,
        now: Instant,
        deadline: Instant,
        encode: impl FnOnce(&Sample) -> io::Result<Frame>,
    ) -> io::Result<bool> {
        self.step(output, now, deadline, true, encode)
    }

    /// Commit one frame to an ordered transport that owns its queued bytes.
    /// Later frames can use any remaining space while the peer acknowledges it.
    pub fn enqueue(
        &mut self,
        output: &mut impl Write,
        now: Instant,
        deadline: Instant,
        encode: impl FnOnce(&Sample) -> io::Result<Frame>,
    ) -> io::Result<bool> {
        self.step(output, now, deadline, false, encode)
    }

    fn step(
        &mut self,
        output: &mut impl Write,
        now: Instant,
        deadline: Instant,
        flush: bool,
        encode: impl FnOnce(&Sample) -> io::Result<Frame>,
    ) -> io::Result<bool> {
        if self.pending.is_none() {
            let Some(sample) = self.latest.take() else {
                return Ok(false);
            };
            self.pending = Some(Pending {
                frame: encode(&sample)?,
                sent: 0,
                deadline,
            });
        }
        let pending = self.pending.as_mut().unwrap();
        if now >= pending.deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let bytes = pending.frame.as_ref();
        if pending.sent < bytes.len() {
            match output.write(&bytes[pending.sent..]) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(count) => pending.sent += count,
                Err(error) if blocked(&error) => return Ok(false),
                Err(error) => return Err(error),
            }
        }
        if pending.sent < bytes.len() {
            return Ok(false);
        }
        let result = if flush { output.flush() } else { Ok(()) };
        match result {
            Ok(()) => {
                self.pending = None;
                Ok(true)
            }
            Err(error) if blocked(&error) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

// Keep the small retry predicate available to cross-crate publisher instances.
#[inline]
fn blocked(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[derive(Default)]
    struct Peer {
        received: Vec<u8>,
        write_blocked: bool,
        flush_blocked: bool,
    }

    impl Write for Peer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.write_blocked {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let count = bytes.len().min(2);
            self.received.extend_from_slice(&bytes[..count]);
            Ok(count)
        }

        fn flush(&mut self) -> io::Result<()> {
            if self.flush_blocked {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            Ok(())
        }
    }

    #[test]
    fn partial_frames_stay_ordered_and_waiting_samples_coalesce() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
        let mut publisher = Publisher::default();
        let mut peer = Peer {
            flush_blocked: true,
            ..Peer::default()
        };
        let encode = |sample: &&'static [u8]| Ok(*sample);

        publisher.offer(b"abc" as &[u8]);
        assert!(!publisher.service(&mut peer, now, deadline, encode).unwrap());
        publisher.offer(b"old");
        publisher.offer(b"new");
        peer.write_blocked = true;
        assert!(!publisher.service(&mut peer, now, deadline, encode).unwrap());
        assert_eq!(peer.received, b"ab");
        peer.write_blocked = false;
        assert!(!publisher.service(&mut peer, now, deadline, encode).unwrap());
        assert_eq!(peer.received, b"abc");
        peer.flush_blocked = false;
        assert!(publisher.service(&mut peer, now, deadline, encode).unwrap());
        assert!(!publisher.service(&mut peer, now, deadline, encode).unwrap());
        assert!(publisher.service(&mut peer, now, deadline, encode).unwrap());
        assert!(publisher.is_idle());
        assert_eq!(peer.received, b"abcnew");
    }

    #[test]
    fn ordered_transport_can_enqueue_next_frame_before_acknowledgment() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
        let mut publisher = Publisher::default();
        let mut peer = Peer {
            flush_blocked: true,
            ..Peer::default()
        };
        let encode = |sample: &&'static [u8]| Ok(*sample);
        publisher.offer(b"abc" as &[u8]);
        assert!(!publisher.enqueue(&mut peer, now, deadline, encode).unwrap());
        assert!(publisher.enqueue(&mut peer, now, deadline, encode).unwrap());
        publisher.offer(b"de");
        assert!(publisher.enqueue(&mut peer, now, deadline, encode).unwrap());
        assert!(publisher.is_idle());
        assert_eq!(peer.received, b"abcde");
    }

    #[test]
    fn timeout_keeps_newest_sample_for_the_replacement_connection() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(1);
        let mut publisher = Publisher::default();
        let mut stalled = Peer::default();
        let encode = |sample: &&'static [u8]| Ok(*sample);

        publisher.offer(b"abc" as &[u8]);
        assert!(!publisher
            .service(&mut stalled, now, deadline, encode)
            .unwrap());
        publisher.offer(b"xy");
        let later = deadline + Duration::from_secs(1);
        assert_eq!(
            publisher
                .service(&mut stalled, deadline, later, encode)
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        publisher.reset_stream();
        let mut replacement = Peer::default();
        assert!(publisher
            .service(&mut replacement, deadline, later, encode)
            .unwrap());
        assert_eq!(stalled.received, b"ab");
        assert_eq!(replacement.received, b"xy");
    }
}
