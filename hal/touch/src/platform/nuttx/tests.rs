use super::*;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::time::{Duration, Instant};

// The real provider owns all lifetime behavior. Only the target record layout
// and readiness source are replaced; this does not qualify the native ABI.
#[no_mangle]
#[allow(unsafe_code)]
extern "C" fn touch_record_layout() -> ffi::Layout {
    ffi::Layout {
        nonblock: 0,
        size: 12,
        point: 4,
        id: 0,
        flags: 1,
        x: 2,
        y: 4,
        down: 1,
        up: 2,
        movement: 4,
        position: 8,
    }
}

#[test]
fn setup_rollback_and_sink_retirement_preserve_exclusive_ownership() {
    struct UnstartedSink;
    impl Drop for UnstartedSink {
        fn drop(&mut self) {
            assert!(matches!(open(|_| true), Err(Error::Busy)));
        }
    }
    let unstarted_sink = || {
        let retained = UnstartedSink;
        move |_| {
            let _ = &retained;
            true
        }
    };
    assert!(matches!(
        open_path("/dev/invalid\0node", unstarted_sink()),
        Err(Error::Io)
    ));
    crate::test_support::events::FAIL_PIPE.store(true, Ordering::Release);
    assert!(matches!(open(unstarted_sink()), Err(Error::Io)));

    struct Sink {
        entered: SyncSender<()>,
        release: Receiver<()>,
    }
    impl Drop for Sink {
        fn drop(&mut self) {
            self.entered.send(()).unwrap();
            self.release.recv_timeout(Duration::from_secs(2)).unwrap();
        }
    }

    let (entered, retired) = sync_channel(1);
    let (release, wait) = sync_channel(1);
    let sink = Sink {
        entered,
        release: wait,
    };
    let mut session = open(move |_| {
        let _ = &sink;
        true
    })
    .unwrap();
    retired.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(!session.is_finished());
    assert!(matches!(open(|_| true), Err(Error::Busy)));
    session.request_stop().unwrap();
    drop(session);
    assert!(matches!(open(|_| true), Err(Error::Busy)));
    release.send(()).unwrap();

    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match open(|_| true) {
            Ok(mut session) => {
                session.join().unwrap();
                // Joining releases acquisition even while the old Session exists.
                let mut reopened = open(|_| true).unwrap();
                reopened.join().unwrap();
                assert!(session.is_finished());
                break;
            }
            Err(Error::Busy) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(1));
            }
            _ => panic!("touch owner did not retire"),
        }
    }
}
