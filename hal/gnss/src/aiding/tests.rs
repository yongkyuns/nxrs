use super::*;
use peripheral::gnss::Report;
use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
};

struct Signal(AtomicBool);
impl Wake for Signal {
    fn wake(&self) -> io::Result<()> {
        if self.0.load(Ordering::Acquire) {
            Err(io::Error::other("wake"))
        } else {
            Ok(())
        }
    }
}
struct Source<'a> {
    steps: std::collections::VecDeque<Progress>,
    started: usize,
    hold_on_completion: Option<&'a Mutex<Slot>>,
    held: Option<std::sync::MutexGuard<'a, Slot>>,
}
impl Receiver for Source<'_> {
    fn configure(&mut self, _: Instant) -> Result<(), Error> {
        Ok(())
    }
    fn restore(&mut self, _: Instant) -> Result<(), Error> {
        Ok(())
    }
    fn read_available(&mut self, _: impl FnMut(Result<Report<'_>, Error>)) -> Result<(), Error> {
        Ok(())
    }
    fn begin_aiding(&mut self, aid: Aid, now_us: u64, _: Instant) -> Result<(), SubmitError> {
        aid.validate(now_us)?;
        self.started += 1;
        Ok(())
    }
    fn advance_aiding(&mut self, _: Instant, _: u64) -> Result<Progress, Error> {
        let progress = self.steps.pop_front().expect("one bounded protocol step");
        if matches!(progress, Progress::Complete(_)) {
            self.held = self.hold_on_completion.map(|slot| {
                slot.try_lock()
                    .expect("protocol runs outside the slot lock")
            });
        }
        Ok(progress)
    }
}
fn hint() -> Aid {
    Aid::Time(TimeAid {
        unix_time_ms: 1_800_000_000_000,
        observed_at_us: acquisition::monotonic_us(),
        uncertainty: Duration::from_millis(20),
        max_age: Duration::from_secs(60),
        drift_ppm: 20,
    })
}
fn source<'a>(steps: impl IntoIterator<Item = Progress>) -> Source<'a> {
    Source {
        steps: steps.into_iter().collect(),
        started: 0,
        hold_on_completion: None,
        held: None,
    }
}
fn advance(owner: &mut Owner, source: &mut Source<'_>) -> bool {
    owner
        .advance(source, Instant::now(), acquisition::monotonic_us())
        .unwrap()
}

#[test]
fn one_request_retains_rejection_until_consumed_even_after_retirement() {
    let (mut handle, mut owner) = channel(
        Capabilities {
            time: true,
            position: false,
        },
        Arc::new(Signal(AtomicBool::new(false))),
    );
    let outcome = Ok(Outcome::Rejected(Rejection::NotReady));
    let mut receiver = source([
        Progress::Writing,
        Progress::Writing,
        Progress::AwaitingAck,
        Progress::Complete(outcome),
    ]);
    handle.try_submit(hint()).unwrap();
    assert_eq!(handle.try_submit(hint()), Err(SubmitError::Busy));
    let now = Instant::now();
    for (step, writable) in [true, true, false].into_iter().enumerate() {
        assert!(!owner
            .advance(
                &mut receiver,
                now + Duration::from_millis(step as u64 * 10),
                acquisition::monotonic_us(),
            )
            .unwrap());
        assert_eq!(owner.writable(), writable);
        assert_eq!(owner.deadline(), Some(now + TRANSACTION_BUDGET));
    }
    assert!(owner
        .advance(
            &mut receiver,
            now + Duration::from_millis(30),
            acquisition::monotonic_us(),
        )
        .unwrap());
    assert_eq!(owner.deadline(), None);
    assert_eq!(handle.try_submit(hint()), Err(SubmitError::Busy));
    owner.close(Ok(Outcome::Cancelled));
    assert_eq!(handle.try_completion(), Some(outcome));
    assert_eq!(handle.try_completion(), None);
    assert_eq!(handle.try_submit(hint()), Err(SubmitError::Stopped));
}

#[test]
fn failed_wake_rolls_back_admission_and_leaves_the_client_reusable() {
    let signal = Arc::new(Signal(AtomicBool::new(true)));
    let (mut handle, mut owner) = channel(
        Capabilities {
            time: true,
            position: false,
        },
        signal.clone(),
    );
    let mut receiver = source([]);
    assert_eq!(handle.try_submit(hint()), Err(SubmitError::Io));
    assert_eq!(handle.try_completion(), None);
    assert!(!advance(&mut owner, &mut receiver));
    assert_eq!(receiver.started, 0);
    signal.0.store(false, Ordering::Release);
    assert_eq!(handle.try_submit(hint()), Ok(()));
    drop(owner);
    assert_eq!(handle.try_completion().unwrap(), Ok(Outcome::Cancelled));
}

#[test]
fn submission_and_owner_contention_are_bounded_and_rearm_progress() {
    let (mut handle, mut owner) = channel(
        Capabilities {
            time: true,
            position: false,
        },
        Arc::new(Signal(AtomicBool::new(false))),
    );
    let shared = handle.shared.clone();
    let guard = shared.slot.lock().unwrap();
    assert_eq!(handle.try_submit(hint()), Err(SubmitError::Busy));
    drop(guard);
    handle.try_submit(hint()).unwrap();
    let mut receiver = source([Progress::Complete(Ok(Outcome::Accepted))]);
    let guard = shared.slot.lock().unwrap();
    assert!(!advance(&mut owner, &mut receiver));
    assert!(owner.deadline().is_some());
    assert_eq!(receiver.started, 0);
    drop(guard);
    assert!(advance(&mut owner, &mut receiver));
    assert_eq!(handle.try_completion().unwrap(), Ok(Outcome::Accepted));
}

#[test]
fn completed_result_survives_publication_contention_repeated_advance_and_close() {
    for publish_before_close in [false, true] {
        let (mut handle, mut owner) = channel(
            Capabilities {
                time: true,
                position: false,
            },
            Arc::new(Signal(AtomicBool::new(false))),
        );
        let shared = handle.shared.clone();
        let outcome = Ok(Outcome::Accepted);
        let mut receiver = source([Progress::Complete(outcome)]);
        receiver.hold_on_completion = Some(&shared.slot);
        handle.try_submit(hint()).unwrap();
        let now = Instant::now();
        for step in 0..3 {
            let now = now + Duration::from_millis(step * 10);
            assert!(!owner
                .advance(&mut receiver, now, acquisition::monotonic_us())
                .unwrap());
            assert!(!owner.writable());
            assert_eq!(owner.deadline(), Some(now + SLOT_RETRY));
            assert_eq!(handle.try_completion(), None);
        }
        assert_eq!(receiver.started, 1);
        drop(receiver.held.take());
        if publish_before_close {
            assert!(owner
                .advance(
                    &mut receiver,
                    now + Duration::from_millis(30),
                    acquisition::monotonic_us(),
                )
                .unwrap());
            assert_eq!(owner.deadline(), None);
        }
        assert_eq!(owner.close(Err(SubmitError::Io)), !publish_before_close);
        assert!(!owner.close(Ok(Outcome::Cancelled)));
        assert!(!owner
            .advance(
                &mut receiver,
                now + Duration::from_millis(40),
                acquisition::monotonic_us(),
            )
            .unwrap());
        assert_eq!(owner.deadline(), None);
        assert_eq!(handle.try_completion(), Some(outcome));
        assert_eq!(handle.try_completion(), None);
        assert_eq!(handle.try_submit(hint()), Err(SubmitError::Stopped));
    }
}

#[test]
fn queued_expiry_is_nonfatal_and_stop_rejects_new_requests_immediately() {
    let (mut handle, mut owner) = channel(
        Capabilities {
            time: true,
            position: false,
        },
        Arc::new(Signal(AtomicBool::new(false))),
    );
    let aid = hint();
    let Aid::Time(time) = aid else { unreachable!() };
    handle.try_submit(aid).unwrap();
    let mut receiver = source([]);
    assert!(owner
        .advance(
            &mut receiver,
            Instant::now(),
            time.observed_at_us + 60_000_001
        )
        .unwrap());
    assert_eq!(handle.try_completion().unwrap(), Err(SubmitError::Expired));
    assert_eq!(receiver.started, 0);
    handle.try_submit(hint()).unwrap();
    owner.stop_handle().request();
    owner.close(Ok(Outcome::Cancelled));
    assert_eq!(handle.try_completion().unwrap(), Ok(Outcome::Cancelled));
    assert_eq!(handle.try_submit(hint()), Err(SubmitError::Stopped));
}

#[test]
fn handle_is_send_sync_and_unsupported_mock_is_honest() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<AidingHandle>();
    let mut session: Box<dyn crate::Session> =
        Box::new(crate::mock_tests::open(|_| Ok(())).unwrap());
    assert!(session.aiding().is_none());
    session.join().unwrap();
}

#[test]
fn retired_client_and_stop_retain_results_without_retaining_wake_resources() {
    struct SignalCount(Arc<std::sync::atomic::AtomicUsize>);
    impl Wake for SignalCount {
        fn wake(&self) -> io::Result<()> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }
    }
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let signal = Arc::new(SignalCount(calls.clone()));
    let lifetime = Arc::downgrade(&signal);
    let (mut handle, mut owner) = channel(
        Capabilities {
            time: true,
            position: false,
        },
        signal,
    );
    let stop = owner.stop_handle();
    handle.try_submit(hint()).unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    let mut receiver = source([Progress::Complete(Ok(Outcome::Accepted))]);
    assert!(advance(&mut owner, &mut receiver));
    drop(owner);
    assert!(lifetime.upgrade().is_none());
    stop.request();
    assert_eq!(handle.try_completion(), Some(Ok(Outcome::Accepted)));
    assert_eq!(handle.try_submit(hint()), Err(SubmitError::Stopped));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}
