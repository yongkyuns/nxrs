//! One authenticated, exclusive maintenance exchange. The transport owner
//! authenticates and enforces its deadline before admitting any operation.
use std::io::{self, Read, Write};

/// Request prefix for one authenticated maintenance command.
pub const REQUEST: &[u8; 4] = b"NXM1";
/// Command accepted; diagnostics additionally send log records.
pub const OK: &[u8; 4] = b"NXMA";
/// Command or requested capability is unavailable.
pub const REJECTED: &[u8; 4] = b"NXMR";
/// Marks the end of a complete diagnostic log exchange.
pub const END: &[u8; 4] = b"NXME";
/// Bounded native RAM log drain, including concurrent writers.
pub const MAX_LOG_FRAMES: usize = 48;
/// Maximum encoded native log bytes in one diagnostic exchange.
pub const MAX_LOG_BYTES: usize = MAX_LOG_FRAMES * (16 + crate::logs::SYSLOG_CHUNK_BYTES);

/// Fixed set of operations available to the authenticated operator.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Command {
    /// Collect a bounded resource snapshot and the native system log.
    Diagnostics = 1,
    /// Select informational Rust logging.
    Info = 2,
    /// Select debug Rust logging.
    Debug = 3,
    /// Request joined retirement and a confirmed reboot.
    Reboot = 4,
}
impl TryFrom<u8> for Command {
    type Error = io::Error;
    fn try_from(value: u8) -> io::Result<Self> {
        match value {
            1 => Ok(Self::Diagnostics),
            2 => Ok(Self::Info),
            3 => Ok(Self::Debug),
            4 => Ok(Self::Reboot),
            _ => Err(io::ErrorKind::InvalidInput.into()),
        }
    }
}

/// Read one operation after the fixed request prefix has been consumed.
pub fn receive<T: Read>(
    io: &mut T,
    mut check: impl FnMut(&mut T) -> io::Result<()>,
) -> io::Result<Command> {
    loop {
        check(io)?;
        let mut command = [0];
        match io.read(&mut command) {
            Ok(1) => return command[0].try_into(),
            Ok(_) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(e),
        }
    }
}

/// Complete a fixed reply before admitting any state-changing operation.
pub fn reply<T: Write>(
    io: &mut T,
    bytes: &[u8; 4],
    mut check: impl FnMut(&mut T) -> io::Result<()>,
) -> io::Result<()> {
    let mut remaining = &bytes[..];
    while !remaining.is_empty() {
        check(io)?;
        match io.write(remaining) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => remaining = &remaining[n..],
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(e),
        }
    }
    loop {
        check(io)?;
        match io.flush() {
            Ok(()) => return Ok(()),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_defined_commands_are_admitted() {
        for value in 0..=u8::MAX {
            let result = receive(&mut &[value][..], |_| Ok(()));
            assert_eq!(result.is_ok(), (1..=4).contains(&value));
        }
        assert_eq!(
            receive(&mut &[][..], |_| Ok(())).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn cancellation_prevents_complete_acknowledgement() {
        struct Partial(Vec<u8>);
        impl Write for Partial {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.push(bytes[0]);
                Ok(1)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let mut transport = Partial(Vec::new());
        let result = reply(&mut transport, OK, |transport| {
            if transport.0.len() == 2 {
                Err(io::ErrorKind::TimedOut.into())
            } else {
                Ok(())
            }
        });
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert_eq!(&transport.0, &OK[..2]);
        let mut transport = Partial(Vec::new());
        reply(&mut transport, OK, |_| Ok(())).unwrap();
        assert_eq!(&transport.0, OK);
    }
}
