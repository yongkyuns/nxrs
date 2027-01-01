//! Task-context worker lifetimes, cancellation and native readiness.
#![deny(unsafe_code)]

#[cfg(target_os = "nuttx")]
mod platform;
#[cfg(target_os = "nuttx")]
pub use platform::nuttx;

mod clock;
pub use clock::capture_instant;

pub mod mock;
#[cfg(feature = "playback")]
pub mod playback;
pub mod probe;
#[cfg(unix)]
pub mod readiness;

use std::{
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Microseconds on the clock shared by acquisition workers. Independent device
/// starts and reopens retain the same timebase.
#[cfg(not(target_os = "nuttx"))]
pub fn monotonic_us() -> u64 {
    static ORIGIN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    ORIGIN
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_micros()
        .try_into()
        .unwrap_or(u64::MAX)
}

#[cfg(target_os = "nuttx")]
pub use platform::nuttx::monotonic_us;

/// Task-context cancellation wake operation supplied by an acquisition owner.
pub trait Wake: Send + Sync + 'static {
    /// Wake a blocked acquisition task so it can observe cancellation.
    fn wake(&self) -> io::Result<()>;
}

struct State<S> {
    stopping: AtomicBool,
    caller: S,
}

/// Owns one acquisition thread, its cancellation source, retained result and shared state.
pub struct Worker<C: Wake, E: Copy, S = ()> {
    cancel: C,
    state: Arc<State<S>>,
    join: Option<JoinHandle<Result<(), E>>>,
    result: Option<Result<(), E>>,
}
impl<C: Wake, E: Copy + Send + 'static, S: Send + Sync + 'static> Worker<C, E, S> {
    /// Share caller-owned state with the task for the lifetime of the worker.
    pub fn start(
        name: &str,
        stack_bytes: usize,
        cancel: C,
        caller: S,
        run: impl FnOnce(&AtomicBool, &S) -> Result<(), E> + Send + 'static,
    ) -> io::Result<Self> {
        let state = Arc::new(State {
            stopping: AtomicBool::new(false),
            caller,
        });
        let shared = state.clone();
        let join = thread::Builder::new()
            .name(name.into())
            .stack_size(stack_bytes)
            .spawn(move || run(&shared.stopping, &shared.caller))?;
        Ok(Self {
            cancel,
            state,
            join: Some(join),
            result: None,
        })
    }
    /// Set the stop request and wake the worker through its cancellation source.
    pub fn request_stop(&self) -> io::Result<()> {
        self.state.stopping.store(true, Ordering::Release);
        wake(&self.cancel)
    }
    /// Whether the worker handle is absent or its thread has completed.
    pub fn is_finished(&self) -> bool {
        self.join.as_ref().is_none_or(JoinHandle::is_finished)
    }
    /// Whether cancellation has been requested.
    pub fn is_stopping(&self) -> bool {
        self.state.stopping.load(Ordering::Acquire)
    }
    /// Borrow the shared state retained by this worker.
    pub fn state(&self) -> &S {
        &self.state.caller
    }
    /// Wait for the worker to finish and return its retained result; map a panic to the
    /// supplied error.
    pub fn join(&mut self, panic_error: E) -> Result<(), E> {
        if let Some(join) = self.join.take() {
            self.result = Some(join.join().unwrap_or(Err(panic_error)));
        }
        self.result.unwrap_or(Ok(()))
    }

    /// Wait for completion without surrendering the handle on timeout.
    pub fn join_until(&mut self, until: Instant, panic_error: E) -> Option<Result<(), E>> {
        if self
            .join
            .as_ref()
            .is_some_and(|join| !wait_finished(join, until))
        {
            return None;
        }
        Some(self.join(panic_error))
    }

    /// Join completed work even if its cancellation source has failed. If a
    /// running worker cannot be woken, retain its handle/resources for retry;
    /// returning that error does not claim quiescence.
    pub fn stop_and_join(&mut self, io_error: E) -> Result<(), E> {
        if !self.is_finished() && self.request_stop().is_err() && !self.is_finished() {
            return Err(io_error);
        }
        self.join(io_error)
    }
}
/// Used only during retirement. Sleep between checks so the owner can run,
/// even when the waiting caller has a higher scheduling priority.
pub fn wait_finished<T>(worker: &JoinHandle<T>, until: Instant) -> bool {
    while !worker.is_finished() {
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return false;
        }
        thread::sleep(remaining.min(Duration::from_millis(10)));
    }
    true
}

fn wake(cancel: &impl Wake) -> io::Result<()> {
    loop {
        match cancel.wake() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}
impl<C: Wake, E: Copy, S> Drop for Worker<C, E, S> {
    fn drop(&mut self) {
        self.state.stopping.store(true, Ordering::Release);
        if self.join.as_ref().is_some_and(|join| !join.is_finished()) {
            let _ = wake(&self.cancel);
        }
        // No hidden join. The worker owns device resources until cleanup completes.
    }
}
