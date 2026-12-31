//! One positive-capacity FIFO with many producers and a single consumer.
//! Storage is reserved at construction; no unbounded or rendezvous mode is
//! compiled for the message type. Only the short queue transaction holds the
//! mutex. Waiting for capacity or an event releases it.
#![forbid(unsafe_code)]

use crate::Timer;
use core::{cell::Cell, marker::PhantomData};
use std::collections::VecDeque;
use std::sync::{
    Arc, Condvar, Mutex,
    mpsc::{RecvTimeoutError, SendError, TryRecvError, TrySendError},
};
use std::time::{Duration, Instant};

struct State<E> {
    queue: VecDeque<E>,
    senders: usize,
    receiver_open: bool,
    receiver_waiting: bool,
    waiting_senders: usize,
}

struct Shared<E> {
    state: Mutex<State<E>>,
    capacity: usize,
    readable: Condvar,
    writable: Condvar,
}

/// Create one bounded MPSC inbox and its first sender.
pub fn bounded<E>(capacity: usize) -> (Sender<E>, Inbox<E>) {
    assert!(capacity > 0, "event inbox capacity must be nonzero");
    let shared = Arc::new(Shared {
        state: Mutex::new(State {
            queue: VecDeque::with_capacity(capacity),
            senders: 1,
            receiver_open: true,
            receiver_waiting: false,
            waiting_senders: 0,
        }),
        capacity,
        readable: Condvar::new(),
        writable: Condvar::new(),
    });
    // On pthread-backed std, the first use can initialize heap-backed native
    // objects. Perform that setup before either endpoint can be published.
    drop(shared.state.lock().unwrap());
    shared.readable.notify_one();
    shared.writable.notify_one();
    (
        Sender {
            shared: shared.clone(),
        },
        Inbox {
            shared,
            single_consumer: PhantomData,
        },
    )
}

/// Producer endpoint for one active entity's private event type.
pub struct Sender<E> {
    shared: Arc<Shared<E>>,
}

impl<E> Clone for Sender<E> {
    fn clone(&self) -> Self {
        let mut state = self.shared.state.lock().unwrap();
        state.senders += 1;
        Self {
            shared: self.shared.clone(),
        }
    }
}

impl<E> Drop for Sender<E> {
    fn drop(&mut self) {
        let wake = {
            let mut state = self.shared.state.lock().unwrap();
            state.senders -= 1;
            state.senders == 0 && state.receiver_waiting
        };
        if wake {
            self.shared.readable.notify_one();
        }
    }
}

impl<E> Sender<E> {
    /// Reliable admission. The producer waits for space only here.
    pub fn send(&self, event: E) -> Result<(), SendError<E>> {
        let mut state = self.shared.state.lock().unwrap();
        while state.receiver_open && state.queue.len() == self.shared.capacity {
            state.waiting_senders += 1;
            state = self.shared.writable.wait(state).unwrap();
            state.waiting_senders -= 1;
        }
        if !state.receiver_open {
            return Err(SendError(event));
        }
        state.queue.push_back(event);
        let wake = state.receiver_waiting;
        drop(state);
        if wake {
            self.shared.readable.notify_one();
        }
        Ok(())
    }

    /// Admission never waits for queue capacity. The queue transaction uses the
    /// target's ordinary mutex; no message handling or wake callback runs in it.
    pub fn try_send(&self, event: E) -> Result<(), TrySendError<E>> {
        let mut state = self.shared.state.lock().unwrap();
        if !state.receiver_open {
            return Err(TrySendError::Disconnected(event));
        }
        if state.queue.len() == self.shared.capacity {
            return Err(TrySendError::Full(event));
        }
        state.queue.push_back(event);
        let wake = state.receiver_waiting;
        drop(state);
        if wake {
            self.shared.readable.notify_one();
        }
        Ok(())
    }
}

/// The unique consumer. Like std's single-consumer receiver, it is Send but
/// deliberately not Sync.
pub struct Inbox<E> {
    shared: Arc<Shared<E>>,
    single_consumer: PhantomData<Cell<()>>,
}

impl<E> Inbox<E> {
    /// Wait for work or disconnection, optionally for a bounded duration.
    /// An available queued message takes precedence over a timeout.
    pub fn wait(&self, timeout: Option<Duration>) -> Result<E, RecvTimeoutError> {
        let timeout = timeout.map(|duration| (Instant::now(), duration));
        self.wait_for::<false>(timeout)
    }

    /// Wait on the FIFO and a caller-owned set of timers at one blocking point.
    ///
    /// The earliest due timer takes precedence over queued messages. Equal
    /// deadlines follow slice order. Timer events are generated on receipt,
    /// so they do not occupy FIFO capacity or need a producer thread.
    /// When all senders close, queued messages drain before disconnection,
    /// and timer delivery stops. Timer priority can delay queued work if
    /// handlers overrun their periods. With no active timers this behaves
    /// like wait(None).
    pub fn wait_with_timers(&self, timers: &mut [Timer<E>]) -> Result<E, RecvTimeoutError> {
        let next = timers
            .iter()
            .enumerate()
            .filter_map(|(index, timer)| timer.deadline().map(|deadline| (index, deadline)))
            .min_by_key(|&(_, deadline)| deadline);
        let Some((index, deadline)) = next else {
            return self.wait(None);
        };
        let now = Instant::now();
        let timeout = deadline.saturating_duration_since(now);
        match self.wait_for::<true>(Some((now, timeout))) {
            Err(RecvTimeoutError::Timeout) => Ok(timers[index].expire(deadline, Instant::now())),
            result => result,
        }
    }

    fn wait_for<const TIMER_FIRST: bool>(
        &self,
        timeout: Option<(Instant, Duration)>,
    ) -> Result<E, RecvTimeoutError> {
        let mut state = self.shared.state.lock().unwrap();
        loop {
            if state.senders == 0 && state.queue.is_empty() {
                return Err(RecvTimeoutError::Disconnected);
            }
            let timer_remaining = if TIMER_FIRST && state.senders != 0 {
                timeout.map(|(start, duration)| duration.saturating_sub(start.elapsed()))
            } else {
                None
            };
            if timer_remaining == Some(Duration::ZERO) {
                return Err(RecvTimeoutError::Timeout);
            }
            if let Some(event) = state.queue.pop_front() {
                let wake = state.waiting_senders != 0;
                drop(state);
                if wake {
                    self.shared.writable.notify_one();
                }
                return Ok(event);
            }
            state = match timeout {
                Some((start, duration)) => {
                    let remaining =
                        timer_remaining.unwrap_or_else(|| duration.saturating_sub(start.elapsed()));
                    if remaining.is_zero() {
                        return Err(RecvTimeoutError::Timeout);
                    }
                    state.receiver_waiting = true;
                    self.shared
                        .readable
                        .wait_timeout(state, remaining)
                        .unwrap()
                        .0
                }
                None => {
                    state.receiver_waiting = true;
                    self.shared.readable.wait(state).unwrap()
                }
            };
            state.receiver_waiting = false;
        }
    }

    /// Inspect the FIFO without waiting for another message.
    pub fn try_recv(&self) -> Result<E, TryRecvError> {
        let mut state = self.shared.state.lock().unwrap();
        if let Some(event) = state.queue.pop_front() {
            let wake = state.waiting_senders != 0;
            drop(state);
            if wake {
                self.shared.writable.notify_one();
            }
            Ok(event)
        } else if state.senders == 0 {
            Err(TryRecvError::Disconnected)
        } else {
            Err(TryRecvError::Empty)
        }
    }
}

impl<E> Drop for Inbox<E> {
    fn drop(&mut self) {
        let queue = {
            let mut state = self.shared.state.lock().unwrap();
            state.receiver_open = false;
            core::mem::take(&mut state.queue)
        };
        self.shared.writable.notify_all();
        // Owned messages can have arbitrary destructors; release the guard
        // before dropping them.
        drop(queue);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloned_senders_fan_in_to_one_inbox() {
        let (a, inbox) = bounded(4);
        let b = a.clone();

        a.send(("a", 1)).unwrap();
        b.send(("b", 1)).unwrap();
        a.send(("a", 2)).unwrap();

        assert_eq!(inbox.wait(None).unwrap(), ("a", 1));
        assert_eq!(inbox.wait(None).unwrap(), ("b", 1));
        assert_eq!(inbox.wait(None).unwrap(), ("a", 2));
    }

    #[test]
    fn bounded_try_send_reports_overload_without_blocking() {
        let (sender, inbox) = bounded(1);
        sender.try_send(1).unwrap();
        assert!(matches!(sender.try_send(2), Err(TrySendError::Full(2))));
        assert_eq!(inbox.wait(None).unwrap(), 1);
    }

    #[test]
    fn timeout_uses_the_same_inbox_wait_point() {
        let (sender, inbox) = bounded::<u8>(1);
        assert_eq!(
            inbox.wait(Some(Duration::from_millis(1))),
            Err(RecvTimeoutError::Timeout)
        );
        sender.send(5).unwrap();
        assert_eq!(inbox.wait(Some(Duration::ZERO)), Ok(5));
    }

    #[test]
    fn wait_without_deadline_uses_the_same_inbox() {
        let (sender, inbox) = bounded(1);
        std::thread::spawn(move || sender.send(7u8).unwrap());
        assert_eq!(inbox.wait(None), Ok(7));
    }

    #[test]
    fn each_concurrent_producer_preserves_its_own_order() {
        let (first, inbox) = bounded(16);
        let second = first.clone();

        let a = std::thread::spawn(move || {
            for sequence in 0..4 {
                first.send(('a', sequence)).unwrap();
            }
        });
        let b = std::thread::spawn(move || {
            for sequence in 0..4 {
                second.send(('b', sequence)).unwrap();
            }
        });

        let mut next_a = 0;
        let mut next_b = 0;
        for _ in 0..8 {
            let (producer, sequence) = inbox.wait(None).unwrap();
            match producer {
                'a' => {
                    assert_eq!(sequence, next_a);
                    next_a += 1;
                }
                'b' => {
                    assert_eq!(sequence, next_b);
                    next_b += 1;
                }
                _ => unreachable!(),
            }
        }

        a.join().unwrap();
        b.join().unwrap();
        assert_eq!((next_a, next_b), (4, 4));
    }

    #[test]
    fn disconnect_is_explicit() {
        let (sender, inbox) = bounded::<u8>(1);
        drop(sender);
        assert!(inbox.wait(None).is_err());
    }

    #[test]
    fn drains_after_last_sender_and_returns_rejected_owned_messages() {
        let (sender, inbox) = bounded(1);
        sender.send(std::string::String::from("first")).unwrap();
        assert_eq!(
            sender.try_send(std::string::String::from("second")),
            Err(TrySendError::Full(std::string::String::from("second")))
        );
        drop(sender);
        assert_eq!(inbox.try_recv().unwrap(), "first");
        assert_eq!(inbox.try_recv(), Err(TryRecvError::Disconnected));

        let (sender, inbox) = bounded(1);
        sender.send(1).unwrap();
        let waiting = std::thread::spawn(move || sender.send(2));
        drop(inbox);
        assert_eq!(waiting.join().unwrap(), Err(SendError(2)));
    }

    #[test]
    fn timers_and_messages_share_the_same_wait() {
        let (sender, inbox) = bounded(1);
        let period = Duration::from_millis(10);
        let start = Instant::now();
        let mut timers = [Timer::periodic(period, || 7u8).unwrap()];
        assert_eq!(inbox.wait_with_timers(&mut timers), Ok(7));
        assert!(start.elapsed() >= period);

        sender.send(9).unwrap();
        timers[0].cancel();
        assert_eq!(inbox.wait_with_timers(&mut timers), Ok(9));
        drop(sender);
        assert_eq!(
            inbox.wait_with_timers(&mut timers),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn due_timers_precede_queued_messages_and_disconnection_ends_wait() {
        let (sender, inbox) = bounded(1);
        let mut timers = [
            Timer::after(Duration::ZERO, || 1u8).unwrap(),
            Timer::after(Duration::ZERO, || 2u8).unwrap(),
            Timer::periodic(Duration::from_secs(10), || 3u8).unwrap(),
        ];
        sender.send(4).unwrap();
        for event in [1, 2] {
            assert_eq!(inbox.wait_with_timers(&mut timers), Ok(event));
        }
        timers[0] = Timer::after(Duration::ZERO, || 1u8).unwrap();
        drop(sender);
        assert_eq!(inbox.wait_with_timers(&mut timers), Ok(4));
        assert_eq!(
            inbox.wait_with_timers(&mut timers),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn full_inbox_wakes_blocking_sender_after_receive() {
        let (sender, inbox) = bounded(1);
        sender.send(1).unwrap();
        let waiting = std::thread::spawn(move || sender.send(2));
        assert_eq!(inbox.wait(None), Ok(1));
        assert_eq!(inbox.wait(None), Ok(2));
        waiting.join().unwrap().unwrap();
    }
}
