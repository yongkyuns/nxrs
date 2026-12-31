//! Shared desktop timer dispatcher. All timing and synchronization use std.
use std::{
    any::Any,
    io,
    marker::PhantomData,
    panic::{self, AssertUnwindSafe},
    sync::{Condvar, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const STACK_BYTES: usize = 64 * 1024;
type Callback = Box<dyn Fn() + Send + Sync + 'static>;

enum Failure {
    Callback { _payload: Box<dyn Any + Send> },
    DeadlineOverflow,
}

struct Registration {
    id: u64,
    deadline: Option<Instant>,
    period: Option<Duration>,
    // The dispatcher temporarily owns this callback while it executes.
    callback: Option<Callback>,
    failure: Option<Failure>,
}

struct State {
    timers: Vec<Registration>,
    next_id: u64,
    worker: Option<JoinHandle<()>>,
    stopping: bool,
}

impl State {
    fn index(&self, id: u64) -> usize {
        self.timers
            .iter()
            .position(|timer| timer.id == id)
            .expect("registered timer missing")
    }
}

static STATE: Mutex<State> = Mutex::new(State {
    timers: Vec::new(),
    next_id: 0,
    worker: None,
    stopping: false,
});
static CHANGED: Condvar = Condvar::new();

pub(crate) struct Timer<F> {
    id: Option<u64>,
    failure: Option<io::ErrorKind>,
    callback: PhantomData<F>,
}

impl<F: Fn() + Send + Sync + 'static> Timer<F> {
    pub(crate) fn start(milliseconds: i32, repeat: bool, callback: F) -> io::Result<Self> {
        let callback: Callback = Box::new(callback);
        let period = Duration::from_millis(milliseconds as u64);
        let caller = thread::current().id();
        let mut state = STATE.lock().unwrap();

        // Timer setup belongs to the owning task. Reject registration from
        // the callback executor, which must not block or own timer handles.
        if state
            .worker
            .as_ref()
            .is_some_and(|worker| worker.thread().id() == caller)
        {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        while state.stopping {
            state = CHANGED.wait(state).unwrap();
        }

        let deadline = Instant::now()
            .checked_add(period)
            .ok_or(io::ErrorKind::InvalidInput)?;
        let id = state.next_id;
        let next_id = id.checked_add(1).ok_or(io::ErrorKind::Other)?;
        state
            .timers
            .try_reserve(1)
            .map_err(|_| io::ErrorKind::OutOfMemory)?;

        if state.worker.is_none() {
            match thread::Builder::new()
                .name("nxrs-timer".into())
                .stack_size(STACK_BYTES)
                .spawn(dispatch)
            {
                Ok(worker) => state.worker = Some(worker),
                Err(error) => {
                    // Failed first registration retains neither storage nor a worker.
                    let storage = std::mem::take(&mut state.timers);
                    drop(state);
                    drop(storage);
                    return Err(error);
                }
            }
        }

        state.next_id = next_id;
        state.timers.push(Registration {
            id,
            deadline: Some(deadline),
            period: repeat.then_some(period),
            callback: Some(callback),
            failure: None,
        });
        drop(state);
        CHANGED.notify_all();

        Ok(Self {
            id: Some(id),
            failure: None,
            callback: PhantomData,
        })
    }
}

impl<F> Timer<F> {
    pub(crate) fn cancel(&mut self) -> io::Result<()> {
        let Some(id) = self.id.take() else {
            return self.failure.map_or(Ok(()), |error| Err(error.into()));
        };

        let mut state = STATE.lock().unwrap();
        let mut index = state.index(id);
        state.timers[index].deadline = None;
        state.timers[index].period = None;

        // Cancellation disables future scheduling and waits for the callback
        // to return to its registration. The worker never holds the lock
        // while invoking user code.
        while state.timers[index].callback.is_none() {
            state = CHANGED.wait(state).unwrap();
            index = state.index(id);
        }
        let retired = state.timers.swap_remove(index);
        let last = state.timers.is_empty();
        let (worker, storage) = if last {
            state.stopping = true;
            (state.worker.take(), Some(std::mem::take(&mut state.timers)))
        } else {
            (None, None)
        };
        drop(state);
        CHANGED.notify_all();

        let worker_failed = if let Some(worker) = worker {
            let result = worker.join();
            // New registrations wait until the old worker has actually exited.
            STATE.lock().unwrap().stopping = false;
            CHANGED.notify_all();
            result.is_err()
        } else {
            false
        };
        self.failure = match retired.failure.as_ref() {
            Some(Failure::Callback { .. }) => Some(io::ErrorKind::Other),
            Some(Failure::DeadlineOverflow) => Some(io::ErrorKind::InvalidInput),
            None if worker_failed => Some(io::ErrorKind::Other),
            None => None,
        };
        // Callback destruction, including arbitrary captured values or a
        // panic payload, occurs after retirement and outside the registry lock.
        drop(retired);
        drop(storage);
        self.failure.map_or(Ok(()), |error| Err(error.into()))
    }
}

impl<F> Drop for Timer<F> {
    fn drop(&mut self) {
        let _ = self.cancel();
    }
}

fn dispatch() {
    let mut state = STATE.lock().unwrap();
    loop {
        if state.stopping {
            return;
        }
        let next = state
            .timers
            .iter()
            .enumerate()
            .filter_map(|(index, timer)| timer.deadline.map(|deadline| (index, deadline)))
            .min_by_key(|&(_, deadline)| deadline);
        let Some((index, deadline)) = next else {
            state = CHANGED.wait(state).unwrap();
            continue;
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        if !remaining.is_zero() {
            state = CHANGED.wait_timeout(state, remaining).unwrap().0;
            continue;
        }

        let timer = &mut state.timers[index];
        let id = timer.id;
        timer.deadline = None;
        let callback = timer.callback.take().expect("timer callback missing");
        drop(state);
        // An unwinding callback retires only that timer, leaving the shared
        // worker available for other deadlines.
        let outcome = panic::catch_unwind(AssertUnwindSafe(|| callback()));
        state = STATE.lock().unwrap();

        let index = state.index(id);
        let timer = &mut state.timers[index];
        timer.callback = Some(callback);
        if let Err(payload) = outcome {
            timer.period = None;
            timer.failure = Some(Failure::Callback { _payload: payload });
        }
        if let Some(period) = timer.period {
            let now = Instant::now();
            timer.deadline = deadline
                .checked_add(period)
                .filter(|next| *next > now)
                .or_else(|| now.checked_add(period));
            if timer.deadline.is_none() {
                timer.period = None;
                timer.failure = Some(Failure::DeadlineOverflow);
            }
        }
        // Wake owners waiting for callback completion.
        CHANGED.notify_all();
    }
}

#[cfg(test)]
mod tests;
