use std::io;
use std::net::{SocketAddrV4, TcpStream};
use std::num::NonZeroU32;
use std::time::Instant;

/// A bounded TCP connection attempt for a caller-driven TLS client.
/// Dropping a pending attempt closes its socket. The caller owns retries.
pub struct TcpDial {
    socket: Option<TcpStream>,
    deadline: Instant,
}

impl TcpDial {
    /// Begin connecting without waiting for the peer.
    pub fn start(peer: SocketAddrV4, deadline: Instant) -> io::Result<Self> {
        Self::start_on(peer, None, deadline)
    }

    /// Select an interface before connect. The OS must support binding the
    /// specified interface, or the attempt fails before any peer traffic.
    pub fn start_on(
        peer: SocketAddrV4,
        interface: Option<NonZeroU32>,
        deadline: Instant,
    ) -> io::Result<Self> {
        Ok(Self {
            socket: Some(crate::platform::tcp_begin(peer, interface)?),
            deadline,
        })
    }

    /// Check once for completion. A returned stream is connected and nonblocking.
    /// An error retires the attempt. Pending attempts must be checked again.
    pub fn poll(&mut self, now: Instant) -> io::Result<Option<TcpStream>> {
        let socket = self.socket.take().ok_or(io::ErrorKind::NotConnected)?;
        if now >= self.deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if crate::platform::tcp_ready(&socket)? {
            if let Some(error) = socket.take_error()? {
                return Err(error);
            }
            match socket.peer_addr() {
                Ok(_) => return Ok(Some(socket)),
                Err(error) if error.kind() == io::ErrorKind::NotConnected => {}
                Err(error) => return Err(error),
            }
        }
        self.socket = Some(socket);
        Ok(None)
    }
}
