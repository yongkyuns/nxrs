//! One bounded request and its retained result for an active receiver session.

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
// Only used when the client is preempted during its short slot publication.
// Sleeping lets that owner release the slot; an immediate retry could starve it.
const SLOT_RETRY: Duration = Duration::from_millis(1);

pub use peripheral::gnss::aiding::{
    Aid, Capabilities, Outcome, PositionAid, Rejection, SubmitError, TimeAid,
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
    Queued(Aid),
    Active,
    Complete(Result<Outcome, SubmitError>),
}

pub(crate) struct Owner {
    shared: Arc<Shared>,
    // A retired client retains its result, never the owner's wake descriptors.
    _wake: Arc<dyn Wake>,
    progress: Progress,
    // The transaction deadline while active, or a mailbox retry while idle or
    // complete. Protocol progress and mailbox contention never wait together.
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
            next_wake: None,
        },
    )
}

impl AidingHandle {
    pub fn capabilities(&self) -> Capabilities {
        self.shared.capabilities
    }

    /// Submit a hint stamped with `gnss::monotonic_us()` in this boot lifetime.
    /// Consume the preceding completion before submitting another hint.
    /// A rejection from this method means that no request was admitted.
    pub fn try_submit(&mut self, aid: Aid) -> Result<(), SubmitError> {
        if self.pending {
            return Err(SubmitError::Busy);
        }
        if !self.shared.accepting.load(Ordering::Acquire) {
            return Err(SubmitError::Stopped);
        }
        let supported = match aid {
            Aid::Time(_) => self.shared.capabilities.time,
            Aid::Position(_) => self.shared.capabilities.position,
        };
        if !supported {
            return Err(SubmitError::Unsupported);
        }
        aid.validate(acquisition::monotonic_us())?;
        let mut slot = self.shared.slot.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => SubmitError::Busy,
            TryLockError::Poisoned(_) => SubmitError::Io,
        })?;
        if !self.shared.accepting.load(Ordering::Acquire) {
            return Err(SubmitError::Stopped);
        }
        let wake = self.shared.wake.upgrade().ok_or(SubmitError::Stopped)?;
        debug_assert!(matches!(*slot, Slot::Empty));
        *slot = Slot::Queued(aid);
        // The pipe is nonblocking. Keep admission and its wake atomic with
        // respect to the owner, so a failed wake can roll back the request.
        if wake.wake().is_err() {
            *slot = Slot::Empty;
            return Err(SubmitError::Io);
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
        matches!(self.progress, Progress::Writing)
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
            let aid = match self.shared.slot.try_lock() {
                Ok(mut slot) => match *slot {
                    Slot::Queued(aid) => {
                        *slot = Slot::Active;
                        Some(aid)
                    }
                    _ => None,
                },
                Err(TryLockError::WouldBlock) => {
                    self.next_wake = Some(now + SLOT_RETRY);
                    return Ok(false);
                }
                Err(TryLockError::Poisoned(_)) => return Err(Error::Io),
            };
            if let Some(aid) = aid {
                let deadline = now + TRANSACTION_BUDGET;
                self.progress = match source.begin_aiding(aid, now_us, deadline) {
                    Ok(()) => {
                        self.next_wake = Some(deadline);
                        Progress::Writing
                    }
                    Err(error) => Progress::Complete(Err(error)),
                };
            }
        }
        if matches!(self.progress, Progress::Writing | Progress::AwaitingAck) {
            self.progress = match source.advance_aiding(now, now_us) {
                Ok(Progress::Idle) => return Err(Error::InvalidData),
                Ok(progress) => progress,
                Err(error) => {
                    self.progress = Progress::Complete(Err(SubmitError::Io));
                    self.next_wake = None;
                    return Err(error);
                }
            };
        }
        let Progress::Complete(result) = self.progress else {
            return Ok(false);
        };
        self.next_wake = None;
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
        let mut slot = self
            .shared
            .slot
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let pending = matches!(*slot, Slot::Queued(_) | Slot::Active);
        if pending {
            *slot = Slot::Complete(result);
        }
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
