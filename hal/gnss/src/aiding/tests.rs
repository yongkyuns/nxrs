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
    artifact: Option<Artifact>,
    transaction_deadline: Option<Instant>,
    hold_on_completion: Option<&'a Mutex<Slot>>,
    held: Option<std::sync::MutexGuard<'a, Slot>>,
}
impl Receiver for Source<'_> {
    fn configure(&mut self, _: Instant) -> Result<Duration, Error> {
        Ok(Duration::from_secs(1))
    }
    fn restore(&mut self, _: Instant) -> Result<(), Error> {
        Ok(())
    }
    fn read_available(&mut self, _: impl FnMut(Result<Report<'_>, Error>)) -> Result<(), Error> {
        Ok(())
    }
    fn begin_aiding(
        &mut self,
        aid: Aid,
        now_us: u64,
        deadline: Instant,
    ) -> Result<(), SubmitError> {
        aid.validate(now_us)?;
        self.started += 1;
        self.transaction_deadline = Some(deadline);
        Ok(())
    }
    fn begin_artifact(
        &mut self,
        artifact: Artifact,
        time: TimeAid,
        now_us: u64,
        deadline: Instant,
    ) -> Result<(), SubmitError> {
        time.at(now_us)?;
        if let Some(slot) = self.hold_on_completion {
            drop(
                slot.try_lock()
                    .expect("artifact admission runs outside the slot lock"),
            );
        }
        self.started += 1;
        self.artifact = Some(artifact);
        self.transaction_deadline = Some(deadline);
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
        artifact: None,
        transaction_deadline: None,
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
            artifact: None,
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
            artifact: None,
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
            artifact: None,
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
                artifact: None,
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
            artifact: None,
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
    let _fixture = crate::test_support::mock_fixture();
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
            artifact: None,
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

const ARTIFACT_FORMAT: FormatId = FormatId(*b"TST2");

fn artifact_capabilities() -> Capabilities {
    Capabilities {
        time: true,
        position: false,
        artifact: Some(ArtifactCapabilities {
            format: ARTIFACT_FORMAT,
            live: true,
            predicted: false,
            max_bytes: 8,
        }),
    }
}

fn artifact() -> Artifact {
    Artifact {
        format: ARTIFACT_FORMAT,
        product: Product::Live,
        data: vec![7, 3, 1, 9].into_boxed_slice(),
    }
}

fn current_time() -> TimeAid {
    let Aid::Time(time) = hint() else {
        unreachable!()
    };
    time
}

fn returned_artifact(
    handle: &mut AidingHandle,
    artifact: Artifact,
    time: TimeAid,
    expected: SubmitError,
) -> Artifact {
    let pointer = artifact.data.as_ptr();
    let bytes = artifact.data.to_vec();
    let (format, product) = (artifact.format, artifact.product);
    let (error, returned) = handle.try_submit_artifact(artifact, time).unwrap_err();
    assert_eq!(error, expected);
    assert_eq!(returned.data.as_ptr(), pointer);
    assert_eq!(&*returned.data, bytes.as_slice());
    assert_eq!((returned.format, returned.product), (format, product));
    returned
}

#[test]
fn opaque_artifact_moves_without_copying_and_shares_the_seed_slot() {
    let (mut handle, mut owner) = channel(
        artifact_capabilities(),
        Arc::new(Signal(AtomicBool::new(false))),
    );
    let data = artifact();
    let pointer = data.data.as_ptr();
    handle.try_submit_artifact(data, current_time()).unwrap();
    assert_eq!(handle.try_submit(hint()), Err(SubmitError::Busy));
    returned_artifact(&mut handle, artifact(), current_time(), SubmitError::Busy);
    let mut receiver = source([
        Progress::Complete(Ok(Outcome::Unconfirmed)),
        Progress::Complete(Ok(Outcome::Accepted)),
    ]);
    let now = Instant::now();
    assert!(owner
        .advance(&mut receiver, now, acquisition::monotonic_us())
        .unwrap());
    let received = receiver.artifact.as_ref().unwrap();
    assert_eq!(received.format, ARTIFACT_FORMAT);
    assert_eq!(received.data.as_ptr(), pointer);
    assert_eq!(&*received.data, &[7, 3, 1, 9]);
    assert_eq!(receiver.transaction_deadline, Some(now + ARTIFACT_BUDGET));
    assert_eq!(handle.try_submit(hint()), Err(SubmitError::Busy));
    returned_artifact(&mut handle, artifact(), current_time(), SubmitError::Busy);
    assert_eq!(handle.try_completion(), Some(Ok(Outcome::Unconfirmed)));
    handle.try_submit(hint()).unwrap();
    returned_artifact(&mut handle, artifact(), current_time(), SubmitError::Busy);
    assert!(owner
        .advance(&mut receiver, now, acquisition::monotonic_us())
        .unwrap());
    assert_eq!(
        receiver.transaction_deadline,
        Some(now + TRANSACTION_BUDGET)
    );
    assert_eq!(handle.try_completion(), Some(Ok(Outcome::Accepted)));
    assert_eq!(receiver.started, 2);
}

#[test]
fn artifact_capability_shape_and_time_rejections_return_the_original_payload() {
    for case in 0..7 {
        let mut capabilities = artifact_capabilities();
        let mut data = artifact();
        let mut time = current_time();
        let expected = match case {
            0 => {
                capabilities.artifact = None;
                SubmitError::Unsupported
            }
            1 => {
                data.format = FormatId(*b"ELSE");
                SubmitError::Unsupported
            }
            2 => {
                data.product = Product::Predicted;
                SubmitError::Unsupported
            }
            3 => {
                data.data = Box::new([]);
                SubmitError::InvalidInput
            }
            4 => {
                data.data = vec![1; 9].into_boxed_slice();
                SubmitError::InvalidInput
            }
            5 => {
                time.max_age = Duration::ZERO;
                SubmitError::InvalidInput
            }
            _ => {
                time.max_age = Duration::from_nanos(1);
                while acquisition::monotonic_us() == time.observed_at_us {
                    std::thread::yield_now();
                }
                SubmitError::Expired
            }
        };
        let (mut handle, mut owner) =
            channel(capabilities, Arc::new(Signal(AtomicBool::new(false))));
        returned_artifact(&mut handle, data, time, expected);
        assert_eq!(handle.try_completion(), None);
        let mut receiver = source([]);
        assert!(!advance(&mut owner, &mut receiver));
        assert_eq!(receiver.started, 0);
    }
}

#[test]
fn artifact_wake_failure_contention_and_stop_return_ownership() {
    let signal = Arc::new(Signal(AtomicBool::new(true)));
    let (mut handle, mut owner) = channel(artifact_capabilities(), signal.clone());
    let data = returned_artifact(&mut handle, artifact(), current_time(), SubmitError::Io);
    assert_eq!(handle.try_completion(), None);
    signal.0.store(false, Ordering::Release);
    let shared = handle.shared.clone();
    let guard = shared.slot.lock().unwrap();
    let data = returned_artifact(&mut handle, data, current_time(), SubmitError::Busy);
    drop(guard);
    handle.try_submit_artifact(data, current_time()).unwrap();
    owner.stop_handle().request();
    owner.close(Ok(Outcome::Cancelled));
    assert_eq!(handle.try_completion(), Some(Ok(Outcome::Cancelled)));
    returned_artifact(
        &mut handle,
        artifact(),
        current_time(),
        SubmitError::Stopped,
    );
}

#[test]
fn poisoned_artifact_mailbox_rejects_without_losing_the_payload() {
    let (mut handle, owner) = channel(
        artifact_capabilities(),
        Arc::new(Signal(AtomicBool::new(false))),
    );
    let shared = handle.shared.clone();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = shared.slot.lock().unwrap();
        panic!("poison fixture");
    }));
    returned_artifact(&mut handle, artifact(), current_time(), SubmitError::Io);
    assert_eq!(handle.try_completion(), None);
    drop(owner);
}

#[test]
fn artifact_pacing_wakes_without_write_interest_and_cannot_extend_the_deadline() {
    let (mut handle, mut owner) = channel(
        artifact_capabilities(),
        Arc::new(Signal(AtomicBool::new(false))),
    );
    let time = current_time();
    handle.try_submit_artifact(artifact(), time).unwrap();
    let now = Instant::now();
    let pace = now + Duration::from_millis(50);
    let deadline = now + ARTIFACT_BUDGET;
    let mut receiver = source([
        Progress::WaitingUntil(pace),
        Progress::Writing,
        Progress::WaitingUntil(deadline + Duration::from_secs(60)),
        Progress::Complete(Ok(Outcome::TimedOut)),
    ]);
    assert!(!owner
        .advance(&mut receiver, now, time.observed_at_us)
        .unwrap());
    assert!(!owner.writable());
    assert_eq!(owner.deadline(), Some(pace));
    assert!(!owner
        .advance(
            &mut receiver,
            pace - Duration::from_millis(1),
            time.observed_at_us,
        )
        .unwrap());
    assert_eq!(receiver.steps.len(), 3);
    assert!(!owner
        .advance(&mut receiver, pace, time.observed_at_us)
        .unwrap());
    assert!(owner.writable());
    assert_eq!(owner.deadline(), Some(deadline));
    assert!(!owner
        .advance(&mut receiver, pace, time.observed_at_us)
        .unwrap());
    assert!(!owner.writable());
    assert_eq!(owner.deadline(), Some(deadline));
    assert!(!owner
        .advance(
            &mut receiver,
            deadline - Duration::from_millis(1),
            time.observed_at_us,
        )
        .unwrap());
    assert_eq!(receiver.steps.len(), 1);
    assert!(owner
        .advance(&mut receiver, deadline, time.observed_at_us)
        .unwrap());
    assert_eq!(handle.try_completion(), Some(Ok(Outcome::TimedOut)));
    assert_eq!(owner.deadline(), None);
}

#[test]
fn artifact_write_deadline_keeps_write_interest_and_wakes_a_quiet_transport() {
    for write_budget in [Duration::from_secs(1), Duration::from_secs(60)] {
        let (mut handle, mut owner) = channel(
            artifact_capabilities(),
            Arc::new(Signal(AtomicBool::new(false))),
        );
        let time = current_time();
        handle.try_submit_artifact(artifact(), time).unwrap();
        let now = Instant::now();
        let write_deadline = now + write_budget;
        let wake = write_deadline.min(now + ARTIFACT_BUDGET);
        let mut receiver = source([
            Progress::WritingUntil(write_deadline),
            Progress::Complete(Ok(Outcome::TimedOut)),
        ]);
        assert!(!owner
            .advance(&mut receiver, now, time.observed_at_us)
            .unwrap());
        assert!(owner.writable());
        // The real UART loop passes this deadline to poll_io. Neither a new
        // NAV report nor POLLOUT is needed to observe the protocol timeout.
        assert_eq!(owner.deadline(), Some(wake));
        assert!(owner
            .advance(&mut receiver, wake, time.observed_at_us)
            .unwrap());
        assert_eq!(handle.try_completion(), Some(Ok(Outcome::TimedOut)));
        assert!(!owner.writable());
        assert_eq!(owner.deadline(), None);
    }
}

#[test]
fn artifact_completion_survives_contention_and_session_retirement() {
    let (mut handle, mut owner) = channel(
        artifact_capabilities(),
        Arc::new(Signal(AtomicBool::new(false))),
    );
    let shared = handle.shared.clone();
    let outcome = Ok(Outcome::Unconfirmed);
    let mut receiver = source([Progress::Complete(outcome)]);
    receiver.hold_on_completion = Some(&shared.slot);
    handle
        .try_submit_artifact(artifact(), current_time())
        .unwrap();
    assert!(!advance(&mut owner, &mut receiver));
    assert!(!owner.writable());
    assert_eq!(handle.try_completion(), None);
    drop(receiver.held.take());
    assert!(owner.close(Err(SubmitError::Io)));
    assert_eq!(handle.try_completion(), Some(outcome));
    assert_eq!(handle.try_completion(), None);
    returned_artifact(
        &mut handle,
        artifact(),
        current_time(),
        SubmitError::Stopped,
    );
}

#[test]
fn artifact_time_is_rechecked_after_queueing_before_receiver_admission() {
    let (mut handle, mut owner) = channel(
        artifact_capabilities(),
        Arc::new(Signal(AtomicBool::new(false))),
    );
    let time = current_time();
    handle.try_submit_artifact(artifact(), time).unwrap();
    let mut receiver = source([]);
    assert!(owner
        .advance(
            &mut receiver,
            Instant::now(),
            time.observed_at_us + 60_000_001,
        )
        .unwrap());
    assert_eq!(receiver.started, 0);
    assert_eq!(handle.try_completion(), Some(Err(SubmitError::Expired)));
    assert_eq!(owner.deadline(), None);
}
