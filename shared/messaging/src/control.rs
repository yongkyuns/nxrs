//! Optional task-context control of a synchronous stream. No worker or inbox.
use crate::{DeliveryError, DeliveryResult, Rejected};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{
    atomic::{AtomicU32, Ordering},
    Arc, Mutex, TryLockError,
};
use std::{boxed::Box, io};

/// Commands that control the stream's sampling gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlRequest {
    /// Pause sampling.
    Pause,
    /// Resume sampling.
    Resume,
    /// Read current stream status.
    Status,
}
/// Opaque request identity assigned by the stream controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RequestId(u64);
/// Failure to admit a control request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestError {
    /// A previous admitted request still has a retained completion.
    Busy,
    /// The shared stream state is contended; retry the nonblocking request.
    Full,
    /// The stream owner has closed.
    Closed,
    /// No further request IDs can be assigned.
    Exhausted,
}
/// Failure to complete an admitted stream control request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlFailure {
    /// The stream stopped before the request could complete.
    Stopped,
}
/// Completion of a previously admitted stream request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlCompletion<S> {
    /// Identity assigned at admission.
    pub id: RequestId,
    /// Original control operation.
    pub request: ControlRequest,
    /// Resulting stream state or a terminal control failure.
    pub result: Result<S, ControlFailure>,
}
/// Cumulative stream production and delivery counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamStats {
    /// Number of produced sample events.
    pub produced: u64,
    /// Number of sample events rejected by the destination.
    pub dropped: u64,
    /// Number of retained stream errors.
    pub errors: u64,
}
/// Snapshot of stream sampling state and counters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamStatus {
    /// Whether sampling is currently enabled.
    pub sampling: bool,
    /// Cumulative stream counters.
    pub stats: StreamStats,
}

struct State {
    sampling: bool,
    closed: bool,
    produced: u64,
    errors: u64,
}
struct Shared {
    state: Mutex<State>,
    dropped: AtomicU32,
}
impl Shared {
    fn snapshot(&self, state: &State) -> StreamStatus {
        StreamStatus {
            sampling: state.sampling,
            stats: StreamStats {
                produced: state.produced,
                dropped: u64::from(self.dropped.load(Ordering::Acquire)),
                errors: state.errors,
            },
        }
    }
    fn drop_sample(&self) {
        // Only the single producer increments this counter.
        let count = self.dropped.load(Ordering::Relaxed);
        self.dropped
            .store(count.saturating_add(1), Ordering::Release);
    }
}

/// Exclusive producer gate. Control is optional; an uncontrolled stream uses
/// its existing direct delivery endpoint. If control is active, a producer
/// never waits for control ownership. A contended sample is explicitly rejected.
pub struct Gate(Arc<Shared>);
/// A control belongs to the handle's existing owner. One immediate completion
/// is retained until read; no request allocates a channel or needs another task.
pub struct Control {
    shared: Arc<Shared>,
    completion: Option<ControlCompletion<StreamStatus>>,
    next: Option<u64>,
    wake: Box<dyn FnMut() + Send>,
}

/// Create paired stream gate and control handles with a caller-supplied wake callback.
pub fn stream(wake: impl FnMut() + Send + 'static) -> (Gate, Control) {
    let shared = Arc::new(Shared {
        state: Mutex::new(State {
            sampling: true,
            closed: false,
            produced: 0,
            errors: 0,
        }),
        dropped: AtomicU32::new(0),
    });
    (
        Gate(shared.clone()),
        Control {
            shared,
            completion: None,
            next: Some(1),
            wake: Box::new(wake),
        },
    )
}
impl Gate {
    /// Use task context, with a bounded nonblocking output endpoint. Intentional
    /// pause drops are counted independently of consumer admission failures.
    pub fn deliver<T>(
        &mut self,
        value: T,
        send: impl FnOnce(T) -> DeliveryResult<T>,
    ) -> DeliveryResult<T> {
        let mut state = match self.0.state.try_lock() {
            Ok(state) => state,
            Err(TryLockError::WouldBlock) => {
                self.0.drop_sample();
                return Err(Rejected {
                    value,
                    error: DeliveryError::Full,
                });
            }
            Err(TryLockError::Poisoned(_)) => {
                return Err(Rejected {
                    value,
                    error: DeliveryError::Closed,
                })
            }
        };
        if !state.sampling {
            self.0.drop_sample();
            return Ok(());
        }
        state.produced = state.produced.saturating_add(1);
        let result = send(value);
        if result
            .as_ref()
            .is_err_and(|error| error.error == DeliveryError::Full)
        {
            self.0.drop_sample();
        }
        result
    }
    /// Count an invalid frame as a stream error. If the state lock is unavailable,
    /// return the original value with `Full` or `Closed` rather than waiting.
    pub fn rejected_frame<T>(&mut self, value: T) -> DeliveryResult<T> {
        let mut state = match self.0.state.try_lock() {
            Ok(state) => state,
            Err(TryLockError::WouldBlock) => {
                return Err(Rejected {
                    value,
                    error: DeliveryError::Full,
                })
            }
            Err(TryLockError::Poisoned(_)) => {
                return Err(Rejected {
                    value,
                    error: DeliveryError::Closed,
                })
            }
        };
        state.errors = state.errors.saturating_add(1);
        Ok(())
    }
}
impl Drop for Gate {
    fn drop(&mut self) {
        self.0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .closed = true;
    }
}
impl Control {
    /// Try to admit and apply a control request without waiting, returning its identity.
    pub fn try_request(&mut self, request: ControlRequest) -> Result<RequestId, RequestError> {
        if self.completion.is_some() {
            return Err(RequestError::Busy);
        }
        let id = RequestId(self.next.ok_or(RequestError::Exhausted)?);
        let status = {
            let mut state = self.shared.state.try_lock().map_err(|error| match error {
                TryLockError::WouldBlock => RequestError::Full,
                TryLockError::Poisoned(_) => RequestError::Closed,
            })?;
            if state.closed {
                return Err(RequestError::Closed);
            }
            Self::apply(&mut state, request);
            self.shared.snapshot(&state)
        };
        self.next = id.0.checked_add(1);
        self.completion = Some(ControlCompletion {
            id,
            request,
            result: Ok(status),
        });
        (self.wake)();
        Ok(id)
    }
    /// Take the next available retained control completion without waiting.
    pub fn try_completion(&mut self) -> Option<ControlCompletion<StreamStatus>> {
        self.completion.take()
    }
    /// Request pausing through the stream gate.
    pub fn pause(&self) -> io::Result<()> {
        self.command(ControlRequest::Pause).map(|_| ())
    }
    /// Request resumption through the stream gate.
    pub fn resume(&self) -> io::Result<()> {
        self.command(ControlRequest::Resume).map(|_| ())
    }
    /// Read the current stream sampling state and counters.
    pub fn status(&self) -> io::Result<StreamStatus> {
        self.command(ControlRequest::Status)
    }
    fn command(&self, request: ControlRequest) -> io::Result<StreamStatus> {
        let mut state = self
            .shared
            .state
            .lock()
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        if state.closed && request != ControlRequest::Status {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        Self::apply(&mut state, request);
        Ok(self.shared.snapshot(&state))
    }
    fn apply(state: &mut State, request: ControlRequest) {
        match request {
            ControlRequest::Pause => state.sampling = false,
            ControlRequest::Resume => state.sampling = true,
            ControlRequest::Status => {}
        }
    }
}

/// Do not re-enter a wake callback which panicked during an earlier notification.
pub struct Notification<W: FnMut()> {
    callback: W,
    available: bool,
}
impl<W: FnMut()> Notification<W> {
    /// Create a notification wrapper using the caller's wake callback.
    pub fn new(callback: W) -> Self {
        Self {
            callback,
            available: true,
        }
    }
    /// Invoke the active wake callback.
    pub fn notify(&mut self) {
        if self.available {
            self.available = false;
            (self.callback)();
            self.available = true;
        }
    }
    /// Retire the notification so future notifications are suppressed.
    pub fn retire(&mut self) {
        if std::thread::panicking() {
            let _ = catch_unwind(AssertUnwindSafe(|| self.notify()));
        } else {
            self.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_retains_completion_and_contention_never_waits_for_the_owner() {
        let (mut gate, mut control) = stream(|| {});
        let id = control.try_request(ControlRequest::Pause).unwrap();
        assert_eq!(
            control.try_request(ControlRequest::Resume),
            Err(RequestError::Busy)
        );
        assert_eq!(control.try_completion().unwrap().id, id);
        gate.deliver(1, |_| panic!("paused sample delivered"))
            .unwrap();
        control.resume().unwrap();
        let owner = control.shared.state.lock().unwrap();
        assert_eq!(
            gate.deliver(2, |_| panic!("contended sample delivered")),
            Err(Rejected {
                value: 2,
                error: DeliveryError::Full
            })
        );
        drop(owner);
        gate.deliver(3, |value| {
            assert_eq!(value, 3);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            control.status().unwrap().stats,
            StreamStats {
                produced: 1,
                dropped: 2,
                errors: 0
            }
        );
        drop(gate);
        assert_eq!(
            control.try_request(ControlRequest::Status),
            Err(RequestError::Closed)
        );
    }

    #[test]
    fn a_panicking_wake_is_not_reentered_on_retirement() {
        let mut count = 0;
        let mut notice = Notification::new(|| {
            count += 1;
            panic!("wake failed");
        });
        assert!(catch_unwind(AssertUnwindSafe(|| notice.notify())).is_err());
        notice.retire();
        assert_eq!(count, 1);
    }
}
