use super::ffi::{tls_tcp_connect, tls_tcp_socket, tls_tcp_writable};
use std::io;
use std::net::{SocketAddrV4, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd};

pub(crate) fn tcp_begin(peer: SocketAddrV4) -> io::Result<TcpStream> {
    // SAFETY: a nonnegative result transfers one newly created descriptor.
    let fd = unsafe { tls_tcp_socket() };
    if fd < 0 {
        return Err(io::Error::from_raw_os_error(-fd));
    }
    // SAFETY: the successful socket call transferred sole ownership of fd.
    let socket = unsafe { TcpStream::from_raw_fd(fd) };
    socket.set_nonblocking(true)?;
    // SAFETY: the stream owns fd and the native call copies the scalar address.
    let result = unsafe { tls_tcp_connect(fd, u32::from(*peer.ip()), peer.port()) };
    if result < 0 {
        return Err(io::Error::from_raw_os_error(-result));
    }
    Ok(socket)
}

pub(crate) fn tcp_ready(socket: &TcpStream) -> io::Result<bool> {
    // SAFETY: the stream keeps the descriptor alive through the zero-time poll.
    let result = unsafe { tls_tcp_writable(socket.as_raw_fd()) };
    if result < 0 {
        let error = io::Error::from_raw_os_error(-result);
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok(result > 0)
}

#[cfg(test)]
mod tests {
    use crate::TcpDial;
    use std::io::{ErrorKind, Read};
    use std::net::{Ipv4Addr, SocketAddr, TcpListener};
    use std::time::{Duration, Instant};

    #[test]
    fn pending_connect_yields_a_nonblocking_stream_or_retires_at_deadline() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let SocketAddr::V4(peer) = listener.local_addr().unwrap() else {
            unreachable!()
        };
        let until = Instant::now() + Duration::from_secs(2);
        let mut dial = TcpDial::start(peer, until).unwrap();
        let mut socket = loop {
            if let Some(socket) = dial.poll(Instant::now()).unwrap() {
                break socket;
            }
            std::thread::yield_now();
        };
        let (_accepted, _) = listener.accept().unwrap();
        assert_eq!(socket.peer_addr().unwrap(), SocketAddr::V4(peer));
        assert_eq!(
            socket.read(&mut [0]).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );

        let mut dial = TcpDial::start(peer, until).unwrap();
        assert_eq!(dial.poll(until).unwrap_err().kind(), ErrorKind::TimedOut);
        assert_eq!(
            dial.poll(until).unwrap_err().kind(),
            ErrorKind::NotConnected
        );
    }
}
