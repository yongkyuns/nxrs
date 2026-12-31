//! Read this process's systemd journal entries through a nonblocking pipe.
use crate::syslog::{lease::Lease, MAX_READ_LEN};
use std::{
    fs,
    io::{self, Read},
    os::{
        fd::AsRawFd,
        unix::{fs::FileTypeExt, net::UnixStream},
    },
    process::{self, Child, ChildStdout, Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

pub use crate::unix_syslog::{prepare, write};

/// One journal follower with exclusive admission and transferable pipe ownership.
#[derive(Debug)]
pub struct Reader {
    child: Child,
    output: ChildStdout,
    _lease: Lease,
}

impl Reader {
    fn spawn(mut command: Command, lease: Lease) -> io::Result<Self> {
        let mut child = command.stdout(Stdio::piped()).spawn()?;
        let output = child.stdout.take().expect("piped journal output missing");
        let reader = Self {
            child,
            output,
            _lease: lease,
        };
        nonblocking(&reader.output)?;
        Ok(reader)
    }
}

impl Read for Reader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let len = bytes.len().min(MAX_READ_LEN);
        match self.output.read(&mut bytes[..len]) {
            Ok(0) => Err(io::ErrorKind::UnexpectedEof.into()),
            result => result,
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Follow only this process's own syslog messages from acquisition onward.
/// Linux hosts without an accessible local systemd journal return Unsupported.
pub fn open() -> io::Result<Reader> {
    let lease = Lease::acquire()?;
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    if !journal_available()? {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let mut command = journalctl();
    command
        .args(["--follow", "--no-tail", "--output=cat", "--all"])
        .arg(format!(
            "--since=@{}.{:06}",
            since.as_secs(),
            since.subsec_micros()
        ))
        .arg(format!("_PID={}", process::id()))
        .arg("_TRANSPORT=syslog");
    Reader::spawn(command, lease).map_err(|error| {
        if matches!(
            error.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
        ) {
            io::ErrorKind::Unsupported.into()
        } else {
            error
        }
    })
}

fn journalctl() -> Command {
    let mut command = Command::new("journalctl");
    command
        .args(["--quiet", "--no-pager", "--local", "--boot=0"])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn journal_available() -> io::Result<bool> {
    if !fs::metadata("/run/systemd/journal/dev-log")
        .is_ok_and(|metadata| metadata.file_type().is_socket())
        || !local_journal_peer()
    {
        return Ok(false);
    }
    // Unique-field queries may include old boots. Compare against the kernel's
    // current boot ID; no log messages enter this probe.
    let Ok(boot_id) = fs::read_to_string("/proc/sys/kernel/random/boot_id") else {
        return Ok(false);
    };
    let boot_id = boot_id.trim().replace('-', "");
    match journalctl().arg("--field=_BOOT_ID").output() {
        Ok(output) => Ok(output.status.success()
            && boot_id.len() == 32
            && output
                .stdout
                .split(u8::is_ascii_whitespace)
                .any(|boot| boot == boot_id.as_bytes())),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

// Journal PIDs are relative to the daemon's namespace. A bind-mounted host
// journal can otherwise match unrelated processes with the same numeric PID.
fn local_journal_peer() -> bool {
    UnixStream::connect("/run/systemd/journal/stdout")
        .is_ok_and(|socket| peer_in_own_namespace(&socket))
}

#[allow(unsafe_code)]
fn peer_in_own_namespace(socket: &UnixStream) -> bool {
    let mut peer = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the connected stream and writable credential buffer are live.
    let result = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut peer as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    if result != 0 || len as usize != std::mem::size_of::<libc::ucred>() || peer.pid <= 0 {
        return false;
    }
    // systemd normally supplies the listening socket from PID 1. Otherwise
    // require a peer in the caller's own namespace.
    peer.pid == 1
        || matches!(
            (fs::read_link("/proc/self/ns/pid"), fs::read_link(format!("/proc/{}/ns/pid", peer.pid))),
            (Ok(ours), Ok(theirs)) if ours == theirs
        )
}

#[allow(unsafe_code)]
fn nonblocking(pipe: &ChildStdout) -> io::Result<()> {
    let fd = pipe.as_raw_fd();
    // SAFETY: the live pipe owns the descriptor throughout these calls.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
