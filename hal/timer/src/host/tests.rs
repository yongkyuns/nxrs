use super::*;
use std::sync::{Arc, mpsc};

const WAIT: Duration = Duration::from_secs(2);
// All tests in this module share the process dispatcher.
static TEST: Mutex<()> = Mutex::new(());

fn stopped() {
    let state = STATE.lock().unwrap();
    assert!(state.worker.is_none());
    assert!(state.timers.is_empty());
    assert_eq!(state.timers.capacity(), 0);
    assert!(!state.stopping);
}

#[test]
fn timers_share_worker_and_last_cancellation_stops_it() {
    let _test = TEST.lock().unwrap();
    let mut late = crate::after(Duration::from_secs(30), || {
        panic!("late timer fired");
    })
    .unwrap();
    let (a, first) = mpsc::channel();
    let (b, second) = mpsc::channel();
    let mut periodic = crate::periodic(Duration::from_millis(10), move || {
        let _ = a.send(thread::current().id());
    })
    .unwrap();
    let mut once = crate::after(Duration::from_millis(10), move || {
        let _ = b.send(thread::current().id());
    })
    .unwrap();
    let worker = first.recv_timeout(WAIT).unwrap();
    assert_eq!(second.recv_timeout(WAIT).unwrap(), worker);
    // The one-shot retains its callback until cancellation.
    assert_eq!(
        second.recv_timeout(Duration::from_millis(30)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    once.cancel().unwrap();
    assert_eq!(second.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    late.cancel().unwrap();
    assert_eq!(first.recv_timeout(WAIT).unwrap(), worker);
    periodic.cancel().unwrap();
    periodic.cancel().unwrap();
    while let Ok(id) = first.try_recv() {
        assert_eq!(id, worker);
    }
    assert_eq!(first.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    stopped();

    let (send, recv) = mpsc::channel();
    let mut restarted = crate::after(Duration::from_millis(1), move || {
        let _ = send.send(thread::current().id());
    })
    .unwrap();
    assert_ne!(recv.recv_timeout(WAIT).unwrap(), worker);
    restarted.cancel().unwrap();
    stopped();
}

#[test]
fn cancellation_joins_running_callback() {
    let _test = TEST.lock().unwrap();
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let callback_gate = gate.clone();
    let (entered, callback_started) = mpsc::channel();
    let (cancel, request) = mpsc::channel();
    let (cancelling, started) = mpsc::channel();
    let (done, finished) = mpsc::channel();
    let owner = thread::spawn(move || {
        let mut timer = crate::periodic(Duration::from_millis(1), move || {
            let _ = entered.send(());
            let (lock, ready) = &*callback_gate;
            drop(
                ready
                    .wait_while(lock.lock().unwrap(), |released| !*released)
                    .unwrap(),
            );
        })
        .unwrap();
        request.recv_timeout(WAIT).unwrap();
        cancelling.send(()).unwrap();
        timer.cancel().unwrap();
        done.send(()).unwrap();
    });

    callback_started.recv_timeout(WAIT).unwrap();
    cancel.send(()).unwrap();
    started.recv_timeout(WAIT).unwrap();
    let early = finished.recv_timeout(Duration::from_millis(30));
    let (lock, ready) = &*gate;
    *lock.lock().unwrap() = true;
    ready.notify_all();
    assert_eq!(early, Err(mpsc::RecvTimeoutError::Timeout));
    finished.recv_timeout(WAIT).unwrap();
    owner.join().unwrap();
    stopped();
}

#[test]
fn callback_panic_does_not_stop_other_timers() {
    let _test = TEST.lock().unwrap();
    let mut panicking = crate::after(Duration::from_millis(1), || {
        panic!("timer callback test");
    })
    .unwrap();
    let (send, recv) = mpsc::channel();
    let mut healthy = crate::after(Duration::from_millis(10), move || {
        let _ = send.send(());
    })
    .unwrap();
    recv.recv_timeout(WAIT).unwrap();
    assert_eq!(panicking.cancel().unwrap_err().kind(), io::ErrorKind::Other);
    healthy.cancel().unwrap();
    stopped();
}

#[test]
fn concurrent_registration_and_retirement_do_not_strand_worker() {
    let _test = TEST.lock().unwrap();
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..8 {
                    let (send, recv) = mpsc::channel();
                    let mut timer = crate::after(Duration::from_millis(1), move || {
                        let _ = send.send(());
                    })
                    .unwrap();
                    recv.recv_timeout(WAIT).unwrap();
                    timer.cancel().unwrap();
                }
            });
        }
    });
    stopped();
}

#[test]
fn callback_cannot_register_a_timer() {
    let _test = TEST.lock().unwrap();
    let (send, recv) = mpsc::channel();
    let mut timer = crate::after(Duration::from_millis(1), move || {
        let result = crate::after(Duration::from_secs(1), || {});
        let _ = send.send(result.err().map(|error| error.kind()));
    })
    .unwrap();
    assert_eq!(
        recv.recv_timeout(WAIT).unwrap(),
        Some(io::ErrorKind::WouldBlock)
    );
    timer.cancel().unwrap();
    stopped();
}
