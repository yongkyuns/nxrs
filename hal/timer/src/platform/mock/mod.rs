//! Explicit host fixture with a blocking, cancellable worker.
use std::{
    io,
    sync::{Arc, Condvar, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(crate) struct Timer<F> {
    stop: Arc<(Mutex<bool>, Condvar)>,
    worker: Option<JoinHandle<F>>,
}

impl<F: Fn() + Send + Sync + 'static> Timer<F> {
    pub(crate) fn start(milliseconds: i32, repeat: bool, callback: F) -> io::Result<Self> {
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let worker_stop = stop.clone();
        let period = Duration::from_millis(milliseconds as u64);
        let worker = thread::Builder::new().stack_size(4096).spawn(move || {
            let mut deadline = Instant::now() + period;
            let (lock, ready) = &*worker_stop;
            loop {
                let mut cancelled = lock.lock().unwrap();
                while !*cancelled {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        break;
                    }
                    cancelled = ready.wait_timeout(cancelled, remaining).unwrap().0;
                }
                if *cancelled {
                    return callback;
                }
                drop(cancelled);
                callback();
                if !repeat {
                    return callback;
                }
                let now = Instant::now();
                deadline += period;
                if deadline <= now {
                    deadline = now + period;
                }
            }
        })?;
        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }
}

impl<F> Timer<F> {
    pub(crate) fn cancel(&mut self) -> io::Result<()> {
        let (lock, ready) = &*self.stop;
        *lock.lock().unwrap() = true;
        ready.notify_one();
        if let Some(worker) = self.worker.take() {
            drop(worker.join().map_err(|_| io::ErrorKind::Other)?);
        }
        Ok(())
    }
}

impl<F> Drop for Timer<F> {
    fn drop(&mut self) {
        let _ = self.cancel();
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn callback_delivery_and_joined_cancellation() {
        let (send, recv) = mpsc::channel();
        let mut timer = crate::periodic(Duration::from_millis(10), move || {
            let _ = send.send(());
        })
        .unwrap();
        for _ in 0..2 {
            recv.recv_timeout(Duration::from_secs(2)).unwrap();
        }
        timer.cancel().unwrap();
        timer.cancel().unwrap();
        // The callback has been dropped and no later callback can execute.
        while recv.try_recv() == Ok(()) {}
        assert_eq!(recv.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn one_shot_retains_callback_until_cancelled() {
        let (send, recv) = mpsc::channel();
        let mut timer = crate::after(Duration::from_millis(10), move || {
            let _ = send.send(());
        })
        .unwrap();
        recv.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(
            recv.recv_timeout(Duration::from_millis(30)),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        timer.cancel().unwrap();
        assert_eq!(recv.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }
}
