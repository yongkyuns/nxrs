//! Signal-driven DMA draining, independent of a slow or preempted consumer.
use crate::{
    session::STOP_TIMEOUT, Block, Capture, DeviceError, Event, OrderedBlock, OrderedError,
    OrderedFault, OrderedStream, Stream, SAMPLES_PER_BLOCK,
};
use acquisition::{Wake, Worker};
use std::{
    sync::{atomic::Ordering, Arc, Mutex, TryLockError},
    time::{Duration, Instant},
};

const READ_TIMEOUT: Duration = Duration::from_millis(100);
const RETIRE_TIMEOUT: Duration = Duration::from_millis(500);

/// Worker reservation for native capture, including the wider host ABI.
pub(crate) const CAPTURE_STACK_BYTES: usize = if usize::BITS == 64 {
    64 * 1024
} else {
    16 * 1024
};

pub(crate) struct Buffered<C: Wake> {
    block: Arc<Mutex<Option<Block>>>,
    worker: Worker<C, DeviceError>,
}

impl<C: Wake> Buffered<C> {
    pub(crate) fn start<T: Capture>(
        cancel: C,
        stack_bytes: usize,
        open: impl FnOnce() -> Result<T, DeviceError> + Send + 'static,
    ) -> Result<Self, DeviceError> {
        let block = Arc::new(Mutex::new(None));
        let mailbox = block.clone();
        let worker = Worker::start("microphone", stack_bytes, cancel, (), move |stop, ()| {
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            let mut input = open()?;
            let result = loop {
                if stop.load(Ordering::Acquire) {
                    break Ok(());
                }
                let mut samples = [0; SAMPLES_PER_BLOCK];
                let read = input.read(Instant::now() + READ_TIMEOUT, &mut samples);
                if stop.load(Ordering::Acquire) {
                    break Ok(());
                }
                match read {
                    Ok(frame) => match mailbox.try_lock() {
                        Ok(mut latest) => *latest = Some(Block { frame, samples }),
                        // Skip a sample when a consumer owns the slot.
                        Err(TryLockError::WouldBlock) => {}
                        Err(TryLockError::Poisoned(_)) => break Err(DeviceError::Io),
                    },
                    Err(error) => break Err(error),
                }
            };
            input.stop(Instant::now() + STOP_TIMEOUT).and(result)
        })
        .map_err(|_| DeviceError::Io)?;
        Ok(Self { block, worker })
    }
}

impl<C: Wake> Stream for Buffered<C> {
    fn take(&mut self) -> Result<Option<Block>, DeviceError> {
        if self.worker.is_finished() {
            self.worker.join(DeviceError::Io)?;
            return Err(DeviceError::Closed);
        }
        if self.worker.is_stopping() {
            return Err(DeviceError::Closed);
        }
        match self.block.try_lock() {
            Ok(mut block) => Ok(block.take()),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Poisoned(_)) => Err(DeviceError::Io),
        }
    }

    fn stop(&mut self) -> Result<(), DeviceError> {
        // A wake error does not justify releasing resources. The read has
        // its own deadline; a stuck native operation retains the worker.
        if !self.worker.is_finished() {
            let _ = self.worker.request_stop();
        }
        self.worker
            .join_until(Instant::now() + RETIRE_TIMEOUT, DeviceError::Io)
            .unwrap_or(Err(DeviceError::Timeout))
    }
}

/// The capture worker offers a borrowed block directly to the ordered
/// consumer. There is no second queue or execution owner between them.
pub(crate) struct Ordered<C: Wake> {
    worker: Worker<C, OrderedError>,
}

impl<C: Wake> Ordered<C> {
    pub(crate) fn start<T: Capture>(
        cancel: C,
        stack_bytes: usize,
        open: impl FnOnce() -> Result<T, DeviceError> + Send + 'static,
        mut sink: impl for<'a> FnMut(Event<'a>) -> messaging::DeliveryResult<Event<'a>> + Send + 'static,
    ) -> Result<Self, DeviceError> {
        let worker = Worker::start("microphone", stack_bytes, cancel, (), move |stop, ()| {
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            let mut input = match open() {
                Ok(input) => input,
                Err(error) => {
                    let fault = OrderedFault::Capture {
                        next_sample: 0,
                        error,
                    };
                    let _ = sink(Event::Failed(fault));
                    return Err(OrderedError::Interrupted {
                        fault,
                        retirement: None,
                    });
                }
            };
            let result = read_ordered(&mut input, stop, &mut sink);
            if let Err(fault) = result {
                let _ = sink(Event::Failed(fault));
            }
            let retirement = input.stop(Instant::now() + STOP_TIMEOUT);
            match result {
                Err(fault) => Err(OrderedError::Interrupted {
                    fault,
                    retirement: retirement.err(),
                }),
                Ok(()) => retirement.map_err(OrderedError::Retirement),
            }
        })
        .map_err(|_| DeviceError::Io)?;
        Ok(Self { worker })
    }
}

fn read_ordered(
    input: &mut impl Capture,
    stop: &std::sync::atomic::AtomicBool,
    sink: &mut impl for<'a> FnMut(Event<'a>) -> messaging::DeliveryResult<Event<'a>>,
) -> Result<(), OrderedFault> {
    let mut next_sample = 0u64;
    let mut block = OrderedBlock {
        first_sample: 0,
        timestamp_us: 0,
        samples: [0; SAMPLES_PER_BLOCK],
    };
    while !stop.load(Ordering::Acquire) {
        let frame = match input.read(Instant::now() + READ_TIMEOUT, &mut block.samples) {
            Ok(frame) => frame,
            // The cancel pipe wakes a blocked reader as Closed. A source
            // whose wake fails still has a read deadline.
            Err(DeviceError::Closed | DeviceError::Timeout) if stop.load(Ordering::Acquire) => {
                return Ok(());
            }
            Err(error) => return Err(OrderedFault::Capture { next_sample, error }),
        };
        let first_sample = frame.first_sample;
        if first_sample != next_sample {
            return Err(OrderedFault::Discontinuity {
                expected: next_sample,
                actual: first_sample,
            });
        }
        next_sample =
            first_sample
                .checked_add(SAMPLES_PER_BLOCK as u64)
                .ok_or(OrderedFault::Capture {
                    next_sample,
                    error: DeviceError::InvalidData,
                })?;
        block.first_sample = first_sample;
        block.timestamp_us = acquisition::monotonic_us();
        // The consumer still owns its endpoint through join. Even when
        // cancellation races completion, deliver this complete block or
        // report its rejection explicitly.
        if let Err(rejected) = sink(Event::Block(&block)) {
            return Err(OrderedFault::Delivery {
                first_sample,
                error: rejected.error,
            });
        }
    }
    Ok(())
}

impl<C: Wake> OrderedStream for Ordered<C> {
    fn request_stop(&mut self) {
        if !self.worker.is_finished() {
            let _ = self.worker.request_stop();
        }
    }

    fn is_finished(&self) -> bool {
        self.worker.is_finished()
    }

    fn join(&mut self) -> Result<(), OrderedError> {
        self.worker
            .join_until(Instant::now() + RETIRE_TIMEOUT, OrderedError::Worker)
            .unwrap_or(Err(OrderedError::Pending))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Frame;
    use std::io;
    use std::sync::mpsc::{self, Receiver, Sender};

    struct Cancel(Sender<Result<u64, DeviceError>>);
    impl Wake for Cancel {
        fn wake(&self) -> io::Result<()> {
            self.0
                .send(Err(DeviceError::Closed))
                .map_err(io::Error::other)
        }
    }

    struct Input {
        next: Receiver<Result<u64, DeviceError>>,
        waiting: Sender<()>,
        stopped: Sender<()>,
    }
    impl Capture for Input {
        fn read(
            &mut self,
            _: Instant,
            samples: &mut [i16; SAMPLES_PER_BLOCK],
        ) -> Result<Frame, DeviceError> {
            self.waiting.send(()).map_err(|_| DeviceError::Io)?;
            // Test input is explicitly paced (including timeout/error events)
            // so host preemption cannot invent a source failure.
            let first_sample = self.next.recv().map_err(|_| DeviceError::Closed)??;
            for (index, sample) in samples.iter_mut().enumerate() {
                *sample = first_sample.wrapping_add(index as u64) as i16;
            }
            Ok(Frame {
                first_sample,
                observed_at: Instant::now(),
            })
        }

        fn stop(&mut self, _: Instant) -> Result<(), DeviceError> {
            self.stopped.send(()).map_err(|_| DeviceError::Io)
        }
    }

    #[test]
    fn retains_only_the_latest_block_and_joins_after_waking_capture() {
        let (tx, rx) = mpsc::channel();
        let (waiting, reading) = mpsc::channel();
        let (stopped, done) = mpsc::channel();
        let mut stream = Buffered::start(Cancel(tx.clone()), 64 * 1024, move || {
            Ok(Input {
                next: rx,
                waiting,
                stopped,
            })
        })
        .unwrap();
        reading.recv_timeout(Duration::from_secs(1)).unwrap();
        for sample in [0, SAMPLES_PER_BLOCK as u64] {
            tx.send(Ok(sample)).unwrap();
            reading.recv_timeout(Duration::from_secs(1)).unwrap();
        }
        let block = stream.take().unwrap().unwrap();
        assert_eq!(block.frame.first_sample, SAMPLES_PER_BLOCK as u64);
        assert_eq!(
            block.samples,
            std::array::from_fn(|index| 320 + index as i16)
        );
        assert!(stream.take().unwrap().is_none());
        assert!(done.try_recv().is_err());
        assert_eq!(stream.stop(), Ok(()));
        assert_eq!(done.try_recv(), Ok(()));
        assert!(matches!(stream.take(), Err(DeviceError::Closed)));
    }

    // The consumer owns these copies. The HAL's borrowed event and error
    // remain small even when this destination cannot admit the block.
    #[allow(
        clippy::large_enum_variant,
        reason = "Test inbox stores complete PCM blocks."
    )]
    #[derive(Debug, Eq, PartialEq)]
    enum Recorded {
        Block(OrderedBlock),
        Failed(OrderedFault),
    }

    fn admit<'a>(
        destination: &mpsc::SyncSender<Recorded>,
        event: Event<'a>,
    ) -> messaging::DeliveryResult<Event<'a>> {
        let value = match event {
            Event::Block(block) => Recorded::Block(block.clone()),
            Event::Failed(fault) => Recorded::Failed(fault),
        };
        destination.try_send(value).map_err(|error| {
            use messaging::{DeliveryError, Rejected};
            let error = match error {
                mpsc::TrySendError::Full(_) => DeliveryError::Full,
                mpsc::TrySendError::Disconnected(_) => DeliveryError::Closed,
            };
            Rejected {
                value: event,
                error,
            }
        })
    }

    struct Fixture {
        stream: Ordered<Cancel>,
        source: Sender<Result<u64, DeviceError>>,
        reading: Receiver<()>,
        stopped: Receiver<()>,
        events: Receiver<Recorded>,
    }

    fn fixture(capacity: usize) -> Fixture {
        let (source, next) = mpsc::channel();
        let (waiting, reading) = mpsc::channel();
        let (stopped, done) = mpsc::channel();
        let (sink, events) = mpsc::sync_channel(capacity);
        let stream = Ordered::start(
            Cancel(source.clone()),
            CAPTURE_STACK_BYTES,
            move || {
                Ok(Input {
                    next,
                    waiting,
                    stopped,
                })
            },
            move |event| admit(&sink, event),
        )
        .unwrap();
        reading.recv_timeout(Duration::from_secs(1)).unwrap();
        Fixture {
            stream,
            source,
            reading,
            stopped: done,
            events,
        }
    }

    #[test]
    fn delivers_every_complete_block_in_order_without_coalescing() {
        let mut fixture = fixture(3);
        for offset in [0, 320, 640] {
            fixture.source.send(Ok(offset)).unwrap();
            fixture
                .reading
                .recv_timeout(Duration::from_secs(1))
                .unwrap();
        }
        fixture.stream.request_stop();
        assert_eq!(fixture.stream.join(), Ok(()));
        assert!(fixture.stream.is_finished());
        assert_eq!(fixture.stopped.try_recv(), Ok(()));

        let mut previous = 0;
        for first_sample in [0, 320, 640] {
            let Recorded::Block(block) = fixture.events.try_recv().unwrap() else {
                panic!("unexpected failure");
            };
            assert_eq!(block.first_sample, first_sample);
            assert_eq!(
                block.samples,
                std::array::from_fn(|index| first_sample as i16 + index as i16)
            );
            assert!(block.timestamp_us >= previous);
            previous = block.timestamp_us;
        }
        assert!(fixture.events.try_recv().is_err());
        assert_eq!(fixture.stream.stop(), Ok(()));
    }

    #[test]
    fn full_destination_retains_prefix_and_rejected_offset_even_without_fault_notification() {
        let mut fixture = fixture(1);
        fixture.source.send(Ok(0)).unwrap();
        fixture
            .reading
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
        fixture.source.send(Ok(320)).unwrap();

        let fault = OrderedFault::Delivery {
            first_sample: 320,
            error: messaging::DeliveryError::Full,
        };
        let expected = Err(OrderedError::Interrupted {
            fault,
            retirement: None,
        });
        assert_eq!(fixture.stream.join(), expected);
        assert_eq!(fixture.stopped.try_recv(), Ok(()));
        let Recorded::Block(block) = fixture.events.try_recv().unwrap() else {
            panic!("accepted prefix was displaced");
        };
        assert_eq!(block.first_sample, 0);
        assert!(fixture.events.try_recv().is_err());
        assert_eq!(fixture.stream.join(), expected);
    }

    #[test]
    fn discontinuity_is_explicit_and_retirement_failure_does_not_hide_it() {
        let mut fixture = fixture(2);
        drop(fixture.stopped); // Inject a failed native retirement result.
        fixture.source.send(Ok(0)).unwrap();
        fixture
            .reading
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
        fixture.source.send(Ok(640)).unwrap();

        let fault = OrderedFault::Discontinuity {
            expected: 320,
            actual: 640,
        };
        assert_eq!(
            fixture.stream.join(),
            Err(OrderedError::Interrupted {
                fault,
                retirement: Some(DeviceError::Io),
            })
        );
        assert!(matches!(
            fixture.events.try_recv().unwrap(),
            Recorded::Block(OrderedBlock {
                first_sample: 0,
                ..
            })
        ));
        assert_eq!(fixture.events.try_recv(), Ok(Recorded::Failed(fault)));
        assert!(fixture.events.try_recv().is_err());
    }

    #[test]
    fn source_failure_reports_next_sample_without_inventing_lost_duration() {
        let mut fixture = fixture(2);
        fixture.source.send(Ok(0)).unwrap();
        fixture
            .reading
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
        fixture.source.send(Err(DeviceError::Timeout)).unwrap();

        let fault = OrderedFault::Capture {
            next_sample: 320,
            error: DeviceError::Timeout,
        };
        assert_eq!(
            fixture.stream.join(),
            Err(OrderedError::Interrupted {
                fault,
                retirement: None,
            })
        );
        assert!(matches!(
            fixture.events.try_recv().unwrap(),
            Recorded::Block(OrderedBlock {
                first_sample: 0,
                ..
            })
        ));
        assert_eq!(fixture.events.try_recv(), Ok(Recorded::Failed(fault)));
        assert_eq!(fixture.stopped.try_recv(), Ok(()));
    }

    #[test]
    fn closed_destination_terminates_and_keeps_first_missing_sample() {
        let mut fixture = fixture(1);
        drop(fixture.events);
        fixture.source.send(Ok(0)).unwrap();
        assert_eq!(
            fixture.stream.join(),
            Err(OrderedError::Interrupted {
                fault: OrderedFault::Delivery {
                    first_sample: 0,
                    error: messaging::DeliveryError::Closed
                },
                retirement: None,
            })
        );
        assert_eq!(fixture.stopped.try_recv(), Ok(()));
    }

    #[test]
    fn delivers_complete_read_when_cancel_races_completion() {
        struct CompleteOnWake(Sender<Result<u64, DeviceError>>);
        impl Wake for CompleteOnWake {
            fn wake(&self) -> io::Result<()> {
                self.0.send(Ok(0)).map_err(io::Error::other)
            }
        }
        let (source, next) = mpsc::channel();
        let (waiting, reading) = mpsc::channel();
        let (stopped, done) = mpsc::channel();
        let (sink, events) = mpsc::sync_channel(1);
        let mut stream = Ordered::start(
            CompleteOnWake(source),
            CAPTURE_STACK_BYTES,
            move || {
                Ok(Input {
                    next,
                    waiting,
                    stopped,
                })
            },
            move |event| admit(&sink, event),
        )
        .unwrap();
        reading.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(stream.stop(), Ok(()));
        assert_eq!(done.try_recv(), Ok(()));
        assert!(matches!(
            events.try_recv().unwrap(),
            Recorded::Block(OrderedBlock {
                first_sample: 0,
                ..
            })
        ));
        assert!(events.try_recv().is_err());
    }
}
