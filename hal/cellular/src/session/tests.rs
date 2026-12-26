use super::*;
use std::{
    io::Read,
    net::Ipv4Addr,
    os::{fd::OwnedFd, unix::net::UnixStream},
    sync::mpsc,
};

fn pipe() -> io::Result<(File, File)> {
    let (read, write) = UnixStream::pair()?;
    Ok((OwnedFd::from(read).into(), OwnedFd::from(write).into()))
}

#[test]
fn cancellation_retains_the_modem_through_timeout_drop_and_failure() {
    // Execute the production lifecycle, replacing the native modem call at
    // its blocking boundary. EOF verifies cancellation wakes an I/O wait.
    let (entered, ready) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let (events, status) = mpsc::channel();
    let mut session = Link::start(
        Some(Notify::Status(Box::new(move |s| events.send(s).unwrap()))),
        pipe,
        move |shared, mut fd| {
            assert!(shared.managed());
            shared.failed(Error::LinkLost);
            shared.publish_route(
                Status::Online {
                    address: Ipv4Addr::new(192, 0, 2, 1),
                },
                core::num::NonZeroU32::new(1),
            );
            entered.send(()).unwrap();
            assert_eq!(fd.read(&mut [0]).unwrap(), 0);
            resume.recv().unwrap();
            // A late successful native ioctl must not resurrect a cancelled link.
            shared.publish(Status::Online {
                address: Ipv4Addr::new(192, 0, 2, 2),
            });
            Ok(())
        },
    )
    .unwrap();
    ready.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(status.try_recv(), Ok(Status::Retrying(Error::LinkLost)));
    assert!(matches!(status.try_recv(), Ok(Status::Online { .. })));
    assert_eq!(session.stop_until(Instant::now()), Err(Error::Timeout));
    assert_eq!(session.state().status, Status::Failed(Error::Timeout));
    assert_eq!(session.state().interface_index, None);
    assert!(matches!(
        Link::start(None, pipe, |_, _| Ok(())),
        Err(Error::Busy)
    ));
    release.send(()).unwrap();
    assert_eq!(
        session.stop_until(Instant::now() + Duration::from_secs(1)),
        Ok(())
    );
    assert_eq!(status.try_recv(), Ok(Status::Stopped));
    assert!(status.try_recv().is_err());
    assert_eq!(session.stop(), Ok(()));

    // Drop must return even when a native operation cannot observe the pipe.
    let (entered, ready) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let (activity, woke) = mpsc::channel();
    let session = Link::start(
        Some(Notify::Activity(Box::new(move || {
            let _ = activity.send(());
        }))),
        pipe,
        move |shared, _| {
            shared.received();
            entered.send(()).unwrap();
            resume.recv().unwrap();
            Ok(())
        },
    )
    .unwrap();
    ready.recv_timeout(Duration::from_secs(1)).unwrap();
    woke.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(session.take_ingress());
    drop(session);
    assert!(matches!(
        Link::start(None, pipe, |_, _| Ok(())),
        Err(Error::Busy)
    ));
    release.send(()).unwrap();
    let until = Instant::now() + Duration::from_secs(1);
    let mut replacement = loop {
        match Link::start(None, pipe, |_, _| Err(Error::RecoveryRequired)) {
            Ok(link) => break link,
            Err(Error::Busy) if Instant::now() < until => thread::sleep(Duration::from_millis(1)),
            _ => panic!("retired modem was not reusable"),
        }
    };
    assert_eq!(replacement.stop(), Err(Error::RecoveryRequired));
    assert_eq!(replacement.stop(), Err(Error::RecoveryRequired));
    assert!(matches!(
        Link::start(None, pipe, |_, _| Ok(())),
        Err(Error::RecoveryRequired)
    ));
    drop(replacement);
    // Simulate a hardware reset between terminal faults, then check a worker
    // that exits through unwinding instead of a native completion result.
    *OWNED.lock().unwrap() = Lease::Available;
    let mut panicked = Link::start(None, pipe, |_, _| panic!("native owner failed")).unwrap();
    assert_eq!(panicked.stop(), Err(Error::RecoveryRequired));
    assert_eq!(
        panicked.state().status,
        Status::Failed(Error::RecoveryRequired)
    );
    assert!(matches!(
        Link::start(None, pipe, |_, _| Ok(())),
        Err(Error::RecoveryRequired)
    ));
}
