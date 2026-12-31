use super::*;
use crate::syslog::Priority;
use std::{
    io::Write,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

static TEST: Mutex<()> = Mutex::new(());

#[allow(unsafe_code)]
fn ready(reader: &Reader, timeout: Duration) -> bool {
    let mut fd = libc::pollfd {
        fd: reader.output.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one initialized pollfd and a live pipe for the entire call.
    unsafe { libc::poll(&mut fd, 1, timeout.as_millis().min(i32::MAX as u128) as i32) > 0 }
}

#[test]
#[allow(unsafe_code)]
fn follower_is_bounded_nonblocking_and_transferable() {
    let _test = TEST.lock().unwrap();
    let (local, _peer) = UnixStream::pair().unwrap();
    assert!(peer_in_own_namespace(&local));
    let mut command = Command::new("cat");
    command.stdin(Stdio::piped());
    let mut reader = Reader::spawn(command, Lease::acquire().unwrap()).unwrap();
    assert_eq!(
        Lease::acquire().unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(reader.read(&mut []).unwrap(), 0);
    let mut bytes = [0; 256];
    assert_eq!(
        reader.read(&mut bytes).unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    reader
        .child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(&[42; 192])
        .unwrap();
    let worker = thread::spawn(move || {
        let mut received = 0;
        while received < 192 {
            assert!(ready(&reader, Duration::from_secs(2)));
            let count = reader.read(&mut bytes).unwrap();
            assert!(count <= MAX_READ_LEN);
            assert!(bytes[..count].iter().all(|&byte| byte == 42));
            received += count;
        }
        assert_eq!(received, 192);
        assert_eq!(
            reader.read(&mut bytes).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        // A stopped follower reports EOF distinctly from an idle, open pipe.
        drop(reader.child.stdin.take());
        assert!(ready(&reader, Duration::from_secs(2)));
        assert_eq!(
            reader.read(&mut bytes).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    });
    worker.join().unwrap();
    let mut command = Command::new("cat");
    command.stdin(Stdio::piped());
    // A live follower can also be cancelled, reaped and replaced.
    let reader = Reader::spawn(command, Lease::acquire().unwrap()).unwrap();
    let pid = reader.child.id() as libc::pid_t;
    drop(reader);
    let mut status = 0;
    // SAFETY: this is the child PID just retired by Reader::drop.
    assert_eq!(
        unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) },
        -1
    );
    assert_eq!(
        io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
    assert!(Lease::acquire().is_ok());
}

#[test]
fn journal_follower_receives_process_syslog_when_available() {
    let _test = TEST.lock().unwrap();
    let mut reader = match open() {
        Ok(reader) => reader,
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            assert!(
                std::env::var_os("NXRS_REQUIRE_LINUX_JOURNAL").is_none(),
                "Linux journal unavailable to the qualification process"
            );
            eprintln!("Linux journal unavailable to this process; integration skipped");
            return;
        }
        Err(error) => panic!("journal reader: {error}"),
    };
    let foreign = format!("nxrs-journal-other-process-{}", process::id());
    let status = Command::new("logger")
        .args(["--priority", "user.info", &foreign])
        .status();
    match status {
        Ok(status) => assert!(status.success()),
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                && std::env::var_os("NXRS_REQUIRE_LINUX_JOURNAL").is_none() =>
        {
            eprintln!("logger unavailable; other-process control skipped");
        }
        Err(error) => panic!("logger control: {error}"),
    }
    let message = format!("nxrs-journal-receive-{}", process::id());
    write(Priority::Info, message.as_bytes()).unwrap();
    // The service can move the open reader to its communications task.
    thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut bytes = [0; MAX_READ_LEN];
        let mut pending = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "journal did not deliver the process syslog message"
            );
            assert!(ready(&reader, remaining), "journal did not become readable");
            match reader.read(&mut bytes) {
                Ok(count) => pending.extend_from_slice(&bytes[..count]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                Err(error) => panic!("journal read: {error}"),
            }
            assert!(!pending
                .windows(foreign.len())
                .any(|bytes| bytes == foreign.as_bytes()));
            if pending
                .windows(message.len())
                .any(|bytes| bytes == message.as_bytes())
            {
                break;
            }
            assert!(pending.len() <= 4096);
        }
    })
    .join()
    .unwrap();
}
