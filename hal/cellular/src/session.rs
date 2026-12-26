//! The existing PPP worker owns the modem, descriptors and admission until it
//! finishes cleanup, including when its caller stops waiting.
use crate::{Error, LinkState, Session, Status};
use std::{
    fs::File,
    io,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, TryLockError,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

// Two modem guard intervals and four command deadlines total 10.2 seconds.
const RETIRE_TIMEOUT: Duration = Duration::from_secs(12);
static OWNED: Mutex<Lease> = Mutex::new(Lease::Available);

#[derive(Clone, Copy)]
enum Lease {
    Available,
    Active,
    Faulted,
}

// If a worker unwinds, cleanup was not acknowledged. This guard lives on
// that worker, so even a detached worker retains the failure of its lease.
struct WorkerLease<'a> {
    shared: &'a Shared,
    completed: bool,
}
impl WorkerLease<'_> {
    fn finish(mut self, result: Result<(), Error>) {
        *OWNED.lock().unwrap_or_else(|e| e.into_inner()) = if result == Err(Error::RecoveryRequired)
        {
            Lease::Faulted
        } else {
            Lease::Available
        };
        self.completed = true;
    }
}
impl Drop for WorkerLease<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.shared
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .update(Status::Failed(Error::RecoveryRequired), None);
            *OWNED.lock().unwrap_or_else(|e| e.into_inner()) = Lease::Faulted;
        }
    }
}

pub(crate) enum Notify {
    Status(Box<dyn Fn(Status) + Send + Sync>),
    Activity(Box<dyn Fn() + Send + Sync>),
}

pub(crate) struct Shared {
    state: Mutex<LinkState>,
    pub(crate) stop: AtomicBool,
    ingress: AtomicBool,
    notify: Option<Notify>,
}

impl Shared {
    pub(crate) fn managed(&self) -> bool {
        self.notify.is_some()
    }

    pub(crate) fn publish(&self, status: Status) {
        self.publish_route(status, None);
    }

    pub(crate) fn publish_route(
        &self,
        status: Status,
        interface_index: Option<core::num::NonZeroU32>,
    ) {
        let changed = {
            let mut state = self.state.lock().unwrap();
            if self.stop.load(Ordering::Acquire)
                && !matches!(status, Status::Stopped | Status::Failed(_))
            {
                return;
            }
            state.update(status, interface_index)
        };
        if changed {
            match &self.notify {
                Some(Notify::Status(notify)) => notify(status),
                Some(Notify::Activity(wake)) => wake(),
                None => {}
            }
        }
    }

    pub(crate) fn received(&self) {
        if let Some(Notify::Activity(wake)) = &self.notify {
            if !self.ingress.swap(true, Ordering::Release) {
                wake();
            }
        }
    }

    pub(crate) fn failed(&self, error: Error) {
        self.publish(
            if self.notify.is_some() && error != Error::RecoveryRequired {
                Status::Retrying(error)
            } else {
                Status::Failed(error)
            },
        );
    }
}

pub(crate) struct Link {
    shared: Arc<Shared>,
    stop: Option<File>,
    worker: Option<JoinHandle<Result<(), Error>>>,
    stopped: Option<Result<(), Error>>,
}

impl Link {
    pub(crate) fn start(
        notify: Option<Notify>,
        pipe: impl FnOnce() -> io::Result<(File, File)>,
        run: impl FnOnce(&Shared, File) -> Result<(), Error> + Send + 'static,
    ) -> Result<Self, Error> {
        let mut lease = OWNED.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => Error::Busy,
            TryLockError::Poisoned(_) => Error::RecoveryRequired,
        })?;
        match *lease {
            Lease::Available => (),
            Lease::Active => return Err(Error::Busy),
            Lease::Faulted => return Err(Error::RecoveryRequired),
        }
        let (stop_read, stop_write) = pipe().map_err(|_| Error::Io)?;
        let shared = Arc::new(Shared {
            state: Mutex::new(LinkState {
                status: Status::Connecting,
                interface_index: None,
                generation: 0,
            }),
            stop: AtomicBool::new(false),
            ingress: AtomicBool::new(false),
            notify,
        });
        let worker = thread::Builder::new()
            .name("cellular".into())
            .stack_size(15 * 1024)
            .spawn({
                let shared = shared.clone();
                move || {
                    let lease = WorkerLease {
                        shared: &shared,
                        completed: false,
                    };
                    let result = run(&shared, stop_read);
                    shared.publish(match result {
                        Ok(()) => Status::Stopped,
                        Err(error) => Status::Failed(error),
                    });
                    lease.finish(result);
                    result
                }
            })
            .map_err(|_| Error::Io)?;
        *lease = Lease::Active;
        Ok(Self {
            shared,
            stop: Some(stop_write),
            worker: Some(worker),
            stopped: None,
        })
    }

    fn request_stop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        // Closing the writer wakes poll on the reader with POLLHUP.
        self.stop = None;
    }

    fn stop_until(&mut self, until: Instant) -> Result<(), Error> {
        self.request_stop();
        if let Some(worker) = &self.worker {
            if !acquisition::wait_finished(worker, until) {
                return Err(Error::Timeout);
            }
        }
        if let Some(worker) = self.worker.take() {
            self.stopped = Some(worker.join().unwrap_or(Err(Error::RecoveryRequired)));
        }
        self.stopped.unwrap_or(Ok(()))
    }
}

impl Session for Link {
    fn status(&self) -> Status {
        self.state().status
    }

    fn state(&self) -> LinkState {
        let mut state = *self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if self.shared.stop.load(Ordering::Acquire)
            && !matches!(state.status, Status::Failed(_))
            && self
                .worker
                .as_ref()
                .is_some_and(|worker| !worker.is_finished())
        {
            state.update(Status::Failed(Error::Timeout), None);
        }
        state
    }

    fn take_ingress(&self) -> bool {
        self.shared.ingress.swap(false, Ordering::AcqRel)
    }

    fn stop(&mut self) -> Result<(), Error> {
        self.stop_until(Instant::now() + RETIRE_TIMEOUT)
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.request_stop();
        // The worker keeps all native resources and the admission. No join
        // or repeated native teardown in the destructor.
    }
}

#[cfg(all(test, unix))]
mod tests;
