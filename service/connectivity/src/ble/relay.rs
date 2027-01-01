//! One bounded byte tunnel over a paired connection.
use std::{
    cell::RefCell,
    io::{self, Read, Write},
    net::SocketAddrV4,
    rc::Rc,
};

/// Frame tag at an application protocol message boundary.
pub const TAG: u8 = 0xa6;
const OPEN: u8 = 1;
const DATA: u8 = 2;
const CLOSE: u8 = 3;
const HEADER: usize = 8;
const CHUNK: usize = 512;

struct Pipe {
    id: u32,
    input: [u8; CHUNK],
    read: usize,
    received: usize,
    frame: [u8; HEADER + CHUNK],
    sent: usize,
    writing: bool,
    opened: bool,
    size: usize,
    closing: bool,
    closed: bool,
}

impl Pipe {
    fn new(id: u32, endpoint: SocketAddrV4) -> Self {
        let mut pipe = Self {
            id,
            input: [0; CHUNK],
            read: 0,
            received: 0,
            frame: [0; HEADER + CHUNK],
            sent: 0,
            writing: false,
            opened: false,
            size: 0,
            closing: false,
            closed: false,
        };
        let mut address = [0; 6];
        address[..4].copy_from_slice(&endpoint.ip().octets());
        address[4..].copy_from_slice(&endpoint.port().to_be_bytes());
        pipe.queue(OPEN, &address);
        pipe
    }

    fn queue(&mut self, kind: u8, data: &[u8]) {
        self.frame[0] = TAG;
        self.frame[1] = kind;
        self.frame[2..6].copy_from_slice(&self.id.to_be_bytes());
        self.frame[6..HEADER].copy_from_slice(&(data.len() as u16).to_be_bytes());
        self.frame[HEADER..][..data.len()].copy_from_slice(data);
        self.sent = 0;
        self.size = HEADER + data.len();
    }

    fn send(&mut self, connection: &mut impl Write) -> io::Result<bool> {
        if self.size == 0 && self.closing {
            self.queue(CLOSE, &[]);
            self.closing = false;
        }
        if self.size == 0 {
            return Ok(false);
        }
        self.writing = true;
        self.opened = true;
        self.sent += write(connection, &self.frame[self.sent..self.size])?;
        if self.sent == self.size {
            self.size = 0;
            self.sent = 0;
            self.writing = false;
        }
        Ok(true)
    }
}

/// A single ordered, nonblocking stream to the caller's approved relay.
/// The phone carries bytes while the caller authenticates the relay over it.
pub struct RelayStream(Rc<RefCell<Pipe>>);

impl Read for RelayStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut pipe = self.0.borrow_mut();
        let count = buffer.len().min(pipe.received - pipe.read);
        if count != 0 {
            buffer[..count].copy_from_slice(&pipe.input[pipe.read..pipe.read + count]);
            pipe.read += count;
            return Ok(count);
        }
        if pipe.closed || buffer.is_empty() {
            Ok(0)
        } else {
            Err(io::ErrorKind::WouldBlock.into())
        }
    }
}

impl Write for RelayStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut pipe = self.0.borrow_mut();
        if pipe.closed {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if pipe.size != 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let count = bytes.len().min(CHUNK);
        if count != 0 {
            pipe.queue(DATA, &bytes[..count]);
        }
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.0.borrow().size == 0 {
            Ok(())
        } else {
            Err(io::ErrorKind::WouldBlock.into())
        }
    }
}

impl tls::Stream for RelayStream {
    fn prepare(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn abort(&mut self) {
        let mut pipe = self.0.borrow_mut();
        if !pipe.closed {
            pipe.closed = true;
            // Preserve a frame already offered to TLS. A retry requires the
            // exact same plaintext even if its first call returned WouldBlock.
            pipe.closing = pipe.opened;
            if !pipe.writing {
                pipe.size = 0;
            }
        }
    }
}

impl Drop for RelayStream {
    fn drop(&mut self) {
        tls::Stream::abort(self);
    }
}

/// Caller-driven tunnel over an authenticated, multiplexed byte stream.
/// The caller admits the destination and services the existing connection.
#[derive(Default)]
pub struct Relay {
    next_id: u32,
    pipe: Option<Rc<RefCell<Pipe>>>,
    header: [u8; HEADER],
    header_len: usize,
    remaining: usize,
}

impl Relay {
    /// Admit a relay connection to the supplied IPv4 socket address.
    pub fn open(&mut self, address: SocketAddrV4) -> io::Result<RelayStream> {
        if self.pipe.is_some() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.next_id = self.next_id.checked_add(1).ok_or(io::ErrorKind::Other)?;
        let pipe = Rc::new(RefCell::new(Pipe::new(self.next_id, address)));
        self.pipe = Some(Rc::clone(&pipe));
        Ok(RelayStream(pipe))
    }

    /// Whether the relay has capacity for another stream.
    pub fn has_slot(&self) -> bool {
        self.pipe.is_none()
    }

    /// Whether relay output bytes remain pending.
    pub fn writing(&self) -> bool {
        self.pipe.as_ref().is_some_and(|pipe| pipe.borrow().writing)
    }

    /// Whether a partial relay input frame is awaiting completion.
    pub fn pending_read(&self) -> bool {
        self.header_len != 0
    }

    /// Begin a relay frame after the caller consumed its tag.
    pub fn begin_read(&mut self) -> io::Result<()> {
        if self.pending_read() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.header[0] = TAG;
        self.header_len = 1;
        Ok(())
    }

    /// Advance the pending relay frame. Retire the connection on a hard error.
    pub fn receive(&mut self, connection: &mut impl Read) -> io::Result<()> {
        if !self.pending_read() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if self.header_len < HEADER {
            self.header_len += read(connection, &mut self.header[self.header_len..])?;
            if self.header_len != HEADER {
                return Ok(());
            }
            self.remaining = u16::from_be_bytes(self.header[6..].try_into().unwrap()).into();
            let valid = match self.header[1] {
                DATA => (1..=CHUNK).contains(&self.remaining),
                CLOSE => self.remaining == 0,
                _ => false,
            };
            if !valid {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }

        let id = u32::from_be_bytes(self.header[2..6].try_into().unwrap());
        if id == 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let active = self
            .pipe
            .as_ref()
            .map(|pipe| pipe.borrow_mut())
            .filter(|pipe| pipe.id == id && !pipe.closed);
        if self.header[1] == CLOSE {
            if let Some(mut pipe) = active {
                pipe.closed = true;
                if !pipe.writing {
                    pipe.size = 0;
                }
            }
        } else if let Some(mut pipe) = active {
            if pipe.read == pipe.received {
                let count = read(connection, &mut pipe.input[..self.remaining])?;
                pipe.read = 0;
                pipe.received = count;
                self.remaining -= count;
            }
        } else {
            let mut discard = [0; 64];
            let count = self.remaining.min(discard.len());
            self.remaining -= read(connection, &mut discard[..count])?;
        }
        if self.remaining == 0 {
            self.header_len = 0;
        }
        Ok(())
    }

    /// Advance pending output to the connection and report whether progress occurred.
    pub fn send(&mut self, connection: &mut impl Write) -> io::Result<bool> {
        let Some(handle) = self.pipe.as_ref() else {
            return Ok(false);
        };
        let mut pipe = handle.borrow_mut();
        let sent = pipe.send(connection)?;
        if pipe.closed && pipe.size == 0 && !pipe.closing {
            drop(pipe);
            self.pipe = None;
        }
        Ok(sent)
    }

    /// Retire the relay's pending I/O and connection state.
    pub fn reset(&mut self) {
        if let Some(pipe) = self.pipe.take() {
            let mut pipe = pipe.borrow_mut();
            pipe.closed = true;
            // This is connection retirement, rather than an ordered peer
            // CLOSE. A retained inner stream must not deliver buffered data.
            pipe.read = 0;
            pipe.received = 0;
            pipe.size = 0;
        }
        self.header_len = 0;
        self.remaining = 0;
    }
}

/// Read one message tag at a frame boundary, retaining nonblocking behavior.
pub fn read_tag(source: &mut impl Read) -> io::Result<Option<u8>> {
    let mut tag = [0];
    Ok((read(source, &mut tag)? != 0).then_some(tag[0]))
}

fn read(source: &mut impl Read, data: &mut [u8]) -> io::Result<usize> {
    match source.read(data) {
        Ok(0) => Err(io::ErrorKind::UnexpectedEof.into()),
        Err(error) if retry(&error) => Ok(0),
        result => result,
    }
}

fn write(sink: &mut impl Write, data: &[u8]) -> io::Result<usize> {
    match sink.write(data) {
        Ok(0) => Err(io::ErrorKind::WriteZero.into()),
        Err(error) if retry(&error) => Ok(0),
        result => result,
    }
}

fn retry(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(relay: &mut Relay, frame: &[u8]) {
        struct ByteAtATime<'a>(&'a [u8]);
        impl Read for ByteAtATime<'_> {
            fn read(&mut self, dst: &mut [u8]) -> io::Result<usize> {
                if self.0.is_empty() {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                self.0.read(&mut dst[..1])
            }
        }

        assert_eq!(frame[0], TAG);
        relay.begin_read().unwrap();
        let mut bytes = ByteAtATime(&frame[1..]);
        while !bytes.0.is_empty() {
            relay.receive(&mut bytes).unwrap();
        }
    }

    #[test]
    fn bounded_stream_preserves_splits_and_rejects_late_bytes_after_cancel() {
        let mut relay = Relay::default();
        let address = "192.0.2.2:8444".parse().unwrap();
        let mut stream = relay.open(address).unwrap();
        assert!(relay.open(address).is_err());
        let mut wire = Vec::new();
        relay.send(&mut wire).unwrap();
        assert_eq!(wire, [0xa6, 1, 0, 0, 0, 1, 0, 6, 192, 0, 2, 2, 0x20, 0xfc]);

        let mut received = Vec::new();
        assert_eq!(
            relay.receive(&mut &[][..]).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        relay.begin_read().unwrap();
        assert_eq!(
            relay.begin_read().unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        relay.receive(&mut &[2, 0, 0, 0, 1, 0, 2, 7][..]).unwrap();
        stream.read_to_end(&mut received).unwrap_err();
        relay.receive(&mut &[8][..]).unwrap();
        assert_eq!(
            stream.read_to_end(&mut received).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert_eq!(received, [7, 8]);

        assert_eq!(stream.write(&[9; CHUNK + 1]).unwrap(), CHUNK);
        let mut first = [0; 1];
        relay.send(&mut &mut first[..]).unwrap();
        assert_eq!(first, [TAG]);
        drop(stream);
        let mut suffix = Vec::new();
        assert!(relay.send(&mut suffix).unwrap());
        assert_eq!(&suffix[..7], &[DATA, 0, 0, 0, 1, 2, 0]);
        assert_eq!(suffix.len(), 7 + CHUNK);
        assert!(relay.send(&mut suffix).unwrap());
        assert_eq!(&suffix[7 + CHUNK..], &[TAG, CLOSE, 0, 0, 0, 1, 0, 0]);
        assert!(relay.has_slot());
    }

    #[test]
    fn retiring_a_peer_discards_buffered_relay_bytes() {
        let mut relay = Relay::default();
        let address = "192.0.2.2:8444".parse().unwrap();
        let mut old = relay.open(address).unwrap();
        relay.send(&mut Vec::new()).unwrap();
        feed(&mut relay, &[TAG, DATA, 0, 0, 0, 1, 0, 1, 123]);
        relay.reset();
        assert_eq!(old.read(&mut [0]).unwrap(), 0);
        assert_eq!(
            old.write(&[1]).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert!(relay.has_slot());
    }

    #[test]
    fn a_peer_close_is_eof_and_bad_frames_fail_closed() {
        let mut relay = Relay::default();
        let address = "192.0.2.2:8444".parse().unwrap();
        let mut old = relay.open(address).unwrap();
        relay.send(&mut Vec::new()).unwrap();
        feed(&mut relay, &[TAG, CLOSE, 0, 0, 0, 1, 0, 0]);
        assert_eq!(old.read(&mut [0]).unwrap(), 0);
        relay.send(&mut Vec::new()).unwrap();
        let mut new = relay.open(address).unwrap();
        feed(&mut relay, &[TAG, DATA, 0, 0, 0, 1, 0, 1, 123]);
        assert_eq!(
            new.read(&mut [0]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );

        relay.begin_read().unwrap();
        let bad: &[u8] = &[DATA, 0, 0, 0, 2, 2, 1];
        assert_eq!(
            relay.receive(&mut &bad[..]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        relay.reset();
        assert_eq!(new.read(&mut [0]).unwrap(), 0);
    }
}
