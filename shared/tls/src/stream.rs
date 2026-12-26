use std::borrow::Borrow;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};

/// Ordered, reliable bytes for a TLS record layer. Reads and writes must
/// return promptly and report temporary lack of progress as WouldBlock.
pub trait Stream: Read + Write {
    /// Preferred maximum application record payload. Constrained transports
    /// retain the small record buffer; byte-stream sockets can amortize I/O.
    fn record_write_limit(&self) -> usize {
        1024
    }

    /// Set up nonblocking operation before the SDK can call the transport.
    fn prepare(&mut self) -> io::Result<()>;

    /// Retire this connection without waiting for the peer. Repeated calls
    /// have the same effect; no queued bytes may enter another connection.
    fn abort(&mut self);

    /// Confirm that a live transport has no readable bytes at this instant.
    /// A fault or unknown queue state returns false.
    fn input_is_empty(&self) -> bool {
        false
    }

    /// Release an owned transport. Custom transports can notify their peer in `abort`.
    fn retire(mut self)
    where
        Self: Sized,
    {
        self.abort();
    }
}

impl Stream for TcpStream {
    fn record_write_limit(&self) -> usize {
        crate::RECORD_BYTES
    }

    fn prepare(&mut self) -> io::Result<()> {
        self.set_nonblocking(true)
    }

    fn abort(&mut self) {
        shutdown_tcp(&*self);
    }

    fn input_is_empty(&self) -> bool {
        // A nonblocking peek observes readiness without consuming a record.
        // EOF and socket errors must still be processed by the TLS adapter.
        self.peek(&mut [0; 1])
            .is_err_and(|error| error.kind() == io::ErrorKind::WouldBlock)
    }

    fn retire(self) {
        crate::platform::retire_tcp(self);
    }
}

pub(crate) fn shutdown_tcp(stream: impl Borrow<TcpStream>) {
    let _ = stream.borrow().shutdown(Shutdown::Both);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    #[test]
    fn tcp_input_probe_preserves_bytes_and_observes_eof() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        stream.prepare().unwrap();
        assert!(stream.input_is_empty());
        peer.write_all(&[42]).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while stream.input_is_empty() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut byte = [0];
        assert_eq!(stream.read(&mut byte).unwrap(), 1);
        assert_eq!(byte, [42]);
        assert!(stream.input_is_empty());
        peer.shutdown(Shutdown::Write).unwrap();
        while stream.input_is_empty() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(stream.read(&mut byte).unwrap(), 0);
    }
}
