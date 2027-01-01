//! Typed producer endpoints for ordinary ordered Protobuf logs. The existing
//! bounded inbox reserves storage at setup and owns its short task-context
//! synchronization. No producer executes the encoder or performs transport I/O.
use super::{ProtoLog, Sink, Stream};
use messaging::{Inbox, Sender};
use std::io;
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc,
};
use std::time::Instant;

#[derive(Default)]
struct State {
    rejected: AtomicUsize,
    failed: AtomicBool,
    closed: AtomicBool,
}

/// Retained producer rejection, failure and closure counters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Status {
    /// Number of records rejected when the bounded queue was full.
    pub rejected: usize,
    /// The record source has failed.
    pub failed: bool,
    /// The producer has closed.
    pub closed: bool,
}

/// Single producer offering typed log records and waking the communications owner.
pub struct Producer<T, Wake: Fn()> {
    sender: Sender<T>,
    state: Arc<State>,
    wake: Wake,
}

/// Single consumer of the bounded typed log queue.
pub struct Source<T> {
    inbox: Inbox<T>,
    state: Arc<State>,
}

/// Allocate before starting the producer. The caller supplies the existing
/// owner's bounded wake (or a bounded service deadline). The single producer
/// retains rejected events as a count, with drop-newest overload. For lossless
/// high-rate scalar capture use the qualified shared pool through the same Sink.
pub fn channel<T, Wake: Fn()>(capacity: usize, wake: Wake) -> (Producer<T, Wake>, Source<T>) {
    let (sender, inbox) = messaging::bounded(capacity);
    let state = Arc::new(State::default());
    (
        Producer {
            sender,
            state: state.clone(),
            wake,
        },
        Source { inbox, state },
    )
}

impl<T, Wake: Fn()> Sink<T> for Producer<T, Wake> {
    fn record(&mut self, value: T) {
        if self.state.failed.load(Ordering::Acquire) || self.sender.try_send(value).is_err() {
            // One producer writes this monotonic, saturating counter.
            let count = self.state.rejected.load(Ordering::Relaxed);
            self.state
                .rejected
                .store(count.saturating_add(1), Ordering::Release);
        }
        (self.wake)();
    }

    fn source_failed(&mut self) {
        self.state.failed.store(true, Ordering::Release);
        (self.wake)();
    }
}

impl<T, Wake: Fn()> Drop for Producer<T, Wake> {
    fn drop(&mut self) {
        self.state.closed.store(true, Ordering::Release);
        (self.wake)();
    }
}

impl<T: ProtoLog> Source<T> {
    /// Read the source's retained failure and rejection state.
    pub fn status(&self) -> Status {
        Status {
            rejected: self.state.rejected.load(Ordering::Acquire),
            failed: self.state.failed.load(Ordering::Acquire),
            closed: self.state.closed.load(Ordering::Acquire),
        }
    }

    /// Take at most one record after the selected stream admits it. Fault and
    /// overflow state stay observable even with a busy or absent transport.
    pub fn offer<const N: usize>(
        &mut self,
        stream: &mut Stream<N>,
        now: Instant,
    ) -> io::Result<bool> {
        stream.offer_proto(now, T::SCHEMA, |output| {
            let Ok(value) = self.inbox.try_recv() else {
                return Ok(None);
            };
            match value.encode(output) {
                Ok(count) => Ok(Some(count)),
                Err(error) => {
                    self.state.failed.store(true, Ordering::Release);
                    Err(error)
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logs::{decode, Kind};

    struct Voltage(u8);
    impl ProtoLog for Voltage {
        const SCHEMA: &'static str = "fixture.Voltage";
        fn encode(&self, bytes: &mut [u8]) -> io::Result<usize> {
            bytes
                .get_mut(..2)
                .ok_or(io::ErrorKind::InvalidInput)?
                .copy_from_slice(&[8, self.0]);
            Ok(2)
        }
    }

    #[test]
    fn producer_only_logs_typed_values_and_retains_loss_during_backpressure() {
        let (mut producer, mut source) = channel(1, || {});
        let now = Instant::now();
        let mut stream = Stream::<128>::default();
        stream
            .offer_syslog(now, |out| {
                out[0] = b'x';
                Ok(1)
            })
            .unwrap();
        producer.record(Voltage(42));
        producer.record(Voltage(43));
        producer.source_failed();
        assert!(!source.offer(&mut stream, now).unwrap());
        assert_eq!(source.status().rejected, 1);
        assert!(source.status().failed);
        stream.service(&mut io::sink(), now).unwrap();
        assert!(source.offer(&mut stream, now).unwrap());
        let mut bytes = Vec::new();
        stream.service(&mut bytes, now).unwrap();
        let record = decode(&bytes).unwrap();
        assert_eq!(
            (record.kind, record.schema, record.payload),
            (Kind::Protobuf, "fixture.Voltage", &[8, 42][..])
        );
        assert!(!source.offer(&mut stream, now).unwrap());
    }
}
