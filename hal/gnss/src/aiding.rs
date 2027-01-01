//! One bounded request and its retained result for an active receiver session.

mod time;
pub use time::TimeSample;

use acquisition::Wake;
use peripheral::gnss::{aiding::Progress, Error, Receiver};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, TryLockError, Weak,
    },
    time::{Duration, Instant},
};

const TRANSACTION_BUDGET: Duration = Duration::from_secs(1);
const ARTIFACT_BUDGET: Duration = Duration::from_secs(30);
// Only used when the client is preempted during its short slot publication.
// Sleeping lets that owner release the slot; an immediate retry could starve it.
const SLOT_RETRY: Duration = Duration::from_millis(1);

pub use peripheral::gnss::aiding::{
    Aid, Artifact, ArtifactCapabilities, Capabilities, FormatId, Outcome, PositionAid, Product,
    Rejection, SubmitError, TimeAid,
};

/// A session's exclusive aiding client, obtained once through `Session::aiding`.
///
/// Admission never waits for a busy slot. Requests allocate no memory. The
/// receiver continues acquiring fixes while its existing owner applies the aid.
pub struct AidingHandle {
    shared: Arc<Shared>,
    pending: bool,
}

struct Shared {
    capabilities: Capabilities,
    wake: Weak<dyn Wake>,
    slot: Mutex<Slot>,
    accepting: AtomicBool,
}

enum Slot {
    Empty,
    Queued(Request),
    Active,
    Complete(Result<Outcome, SubmitError>),
}

enum Request {
    Seed(Aid),
    Artifact(Artifact, TimeAid),
}

impl Request {
    fn validate(&self, capabilities: Capabilities, now_us: u64) -> Result<(), SubmitError> {
        match self {
            Self::Seed(aid) => {
                let supported = match aid {
                    Aid::Time(_) => capabilities.time,
                    Aid::Position(_) => capabilities.position,
                };
                if !supported {
                    return Err(SubmitError::Unsupported);
                }
                aid.validate(now_us)
            }
            Self::Artifact(artifact, time) => {
                let supported = capabilities.artifact.ok_or(SubmitError::Unsupported)?;
                let product = match artifact.product {
                    Product::Live => supported.live,
                    Product::Predicted => supported.predicted,
                };
                if artifact.format != supported.format || !product {
                    return Err(SubmitError::Unsupported);
                }
                if artifact.data.is_empty() || artifact.data.len() > supported.max_bytes {
                    return Err(SubmitError::InvalidInput);
                }
                time.at(now_us).map(|_| ())
            }
        }
    }
}

pub(crate) struct Owner {
    shared: Arc<Shared>,
    // A retired client retains its result, never the owner's wake descriptors.
    _wake: Arc<dyn Wake>,
    progress: Progress,
    transaction_deadline: Option<Instant>,
    // One wait combines protocol pacing with its transaction deadline. Mailbox
    // contention only needs a retry while claiming or publishing the slot.
    next_wake: Option<Instant>,
}

pub(crate) struct Stop(Arc<Shared>);
impl Stop {
    pub(crate) fn request(&self) {
        self.0.accepting.store(false, Ordering::Release);
    }
}

pub(crate) fn channel(capabilities: Capabilities, wake: Arc<dyn Wake>) -> (AidingHandle, Owner) {
    let shared = Arc::new(Shared {
        capabilities,
        wake: Arc::downgrade(&wake),
        slot: Mutex::new(Slot::Empty),
        accepting: AtomicBool::new(true),
    });
    (
        AidingHandle {
            shared: shared.clone(),
            pending: false,
        },
        Owner {
            shared,
            _wake: wake,
            progress: Progress::Idle,
            transaction_deadline: None,
            next_wake: None,
        },
    )
}

impl AidingHandle {
    /// Report aiding capabilities of the connected receiver.
    pub fn capabilities(&self) -> Capabilities {
        self.shared.capabilities
    }

    /// Submit a hint stamped with `gnss::monotonic_us()` in this boot lifetime.
    /// Consume the preceding completion before submitting another hint.
    /// A rejection from this method means that no request was admitted.
    pub fn try_submit(&mut self, aid: Aid) -> Result<(), SubmitError> {
        self.submit(Request::Seed(aid)).map_err(|(error, _)| error)
    }

    /// Transfer one complete artifact with a fresh current-time estimate.
    /// Every admission failure returns the original payload allocation. This
    /// shares the seed slot, including its retained completion, and allocates
    /// no memory. Receiver-specific validation occurs before any UART write.
    pub fn try_submit_artifact(
        &mut self,
        artifact: Artifact,
        time: TimeAid,
    ) -> Result<(), (SubmitError, Artifact)> {
        self.submit(Request::Artifact(artifact, time))
            .map_err(|(error, request)| {
                let Request::Artifact(artifact, _) = request else {
                    unreachable!("submission returns its original request")
                };
                (error, artifact)
            })
    }

    fn submit(&mut self, request: Request) -> Result<(), (SubmitError, Request)> {
        if self.pending {
            return Err((SubmitError::Busy, request));
        }
        if !self.shared.accepting.load(Ordering::Acquire) {
            return Err((SubmitError::Stopped, request));
        }
        if let Err(error) = request.validate(self.shared.capabilities, acquisition::monotonic_us())
        {
            return Err((error, request));
        }
        let mut slot = match self.shared.slot.try_lock() {
            Ok(slot) => slot,
            Err(TryLockError::WouldBlock) => return Err((SubmitError::Busy, request)),
            Err(TryLockError::Poisoned(_)) => return Err((SubmitError::Io, request)),
        };
        if !self.shared.accepting.load(Ordering::Acquire) {
            return Err((SubmitError::Stopped, request));
        }
        let Some(wake) = self.shared.wake.upgrade() else {
            return Err((SubmitError::Stopped, request));
        };
        debug_assert!(matches!(*slot, Slot::Empty));
        *slot = Slot::Queued(request);
        // The pipe is nonblocking. Keep admission and its wake atomic with
        // respect to the owner, so a failed wake can roll back the request.
        if wake.wake().is_err() {
            let Slot::Queued(request) = std::mem::replace(&mut *slot, Slot::Empty) else {
                unreachable!("admission owns the queued slot")
            };
            return Err((SubmitError::Io, request));
        }
        self.pending = true;
        Ok(())
    }

    /// Reconcile after `Event::AidingReady`, other wakes, and before waiting.
    /// A notification may be coalesced or rejected; this result remains retained.
    /// Reading it releases this handle's one outstanding request.
    pub fn try_completion(&mut self) -> Option<Result<Outcome, SubmitError>> {
        if !self.pending {
            return None;
        }
        let mut slot = match self.shared.slot.try_lock() {
            Ok(slot) => slot,
            Err(TryLockError::WouldBlock) => return None,
            Err(TryLockError::Poisoned(error)) => error.into_inner(),
        };
        let Slot::Complete(completion) = *slot else {
            return None;
        };
        *slot = Slot::Empty;
        self.pending = false;
        Some(completion)
    }
}

impl Owner {
    pub(crate) fn stop_handle(&self) -> Stop {
        Stop(self.shared.clone())
    }
    pub(crate) fn writable(&self) -> bool {
        matches!(self.progress, Progress::Writing | Progress::WritingUntil(_))
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.next_wake
    }

    /// One bounded protocol step. All serial I/O and delivery occur outside
    /// the slot lock; contention re-arms the owner's existing wait deadline.
    pub(crate) fn advance(
        &mut self,
        source: &mut impl Receiver,
        now: Instant,
        now_us: u64,
    ) -> Result<bool, Error> {
        if matches!(self.progress, Progress::Idle) {
            self.next_wake = None;
            let request = match self.shared.slot.try_lock() {
                Ok(mut slot) => match std::mem::replace(&mut *slot, Slot::Active) {
                    Slot::Queued(request) => Some(request),
                    previous => {
                        *slot = previous;
                        None
                    }
                },
                Err(TryLockError::WouldBlock) => {
                    self.next_wake = Some(now + SLOT_RETRY);
                    return Ok(false);
                }
                Err(TryLockError::Poisoned(_)) => return Err(Error::Io),
            };
            if let Some(request) = request {
                let budget = match &request {
                    Request::Seed(_) => TRANSACTION_BUDGET,
                    Request::Artifact(..) => ARTIFACT_BUDGET,
                };
                let deadline = now + budget;
                let begun = request
                    .validate(self.shared.capabilities, now_us)
                    .and_then(|()| match request {
                        Request::Seed(aid) => source.begin_aiding(aid, now_us, deadline),
                        Request::Artifact(artifact, time) => {
                            source.begin_artifact(artifact, time, now_us, deadline)
                        }
                    });
                self.progress = match begun {
                    Ok(()) => {
                        self.transaction_deadline = Some(deadline);
                        self.next_wake = Some(deadline);
                        Progress::Writing
                    }
                    Err(error) => Progress::Complete(Err(error)),
                };
            }
        }
        if matches!(
            self.progress,
            Progress::Writing
                | Progress::WritingUntil(_)
                | Progress::AwaitingAck
                | Progress::WaitingUntil(_)
        ) {
            let deadline = self.transaction_deadline.ok_or(Error::InvalidData)?;
            if let Progress::WaitingUntil(until) = self.progress {
                if now < until.min(deadline) {
                    return Ok(false);
                }
            }
            self.progress = match source.advance_aiding(now, now_us) {
                Ok(Progress::Idle) => return Err(Error::InvalidData),
                Ok(progress) => progress,
                Err(error) => {
                    self.progress = Progress::Complete(Err(SubmitError::Io));
                    self.transaction_deadline = None;
                    self.next_wake = None;
                    return Err(error);
                }
            };
            self.next_wake = Some(match self.progress {
                Progress::WritingUntil(until) | Progress::WaitingUntil(until) => {
                    until.min(deadline)
                }
                _ => deadline,
            });
        }
        let Progress::Complete(result) = self.progress else {
            return Ok(false);
        };
        self.next_wake = None;
        self.transaction_deadline = None;
        match self.shared.slot.try_lock() {
            Ok(mut slot) => {
                debug_assert!(matches!(*slot, Slot::Active));
                *slot = Slot::Complete(result);
                self.progress = Progress::Idle;
                Ok(true)
            }
            Err(TryLockError::WouldBlock) => {
                self.next_wake = Some(now + SLOT_RETRY);
                Ok(false)
            }
            Err(TryLockError::Poisoned(_)) => Err(Error::Io),
        }
    }

    /// Joined teardown is outside acquisition dispatch. Preserve a completed
    /// result, and retire any operation which the receiver did not finish.
    pub(crate) fn close(&mut self, result: Result<Outcome, SubmitError>) -> bool {
        self.shared.accepting.store(false, Ordering::Release);
        let result = match self.progress {
            Progress::Complete(result) => result,
            _ => result,
        };
        self.progress = Progress::Idle;
        self.next_wake = None;
        self.transaction_deadline = None;
        let mut slot = self
            .shared
            .slot
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let pending = matches!(*slot, Slot::Queued(_) | Slot::Active);
        let retired = pending.then(|| std::mem::replace(&mut *slot, Slot::Complete(result)));
        drop(slot);
        // A queued artifact releases its payload outside the mailbox lock.
        drop(retired);
        pending
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.close(Ok(Outcome::Cancelled));
    }
}

#[cfg(test)]
mod tests;
