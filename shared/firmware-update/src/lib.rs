//! One bounded firmware upload on an already authenticated transport. The
//! receiver can retain an image in RAM or stream it to a staging owner. The
//! bootloader owns image authentication and trial admission.
#![forbid(unsafe_code)]
use std::io::{self, Read, Write};

mod upload;
pub use upload::Upload;

/// Firmware upload request magic bytes.
pub const REQUEST: &[u8; 4] = b"NXU1";
/// Request the current confirmed image version over the authenticated transport.
pub const INFO_REQUEST: &[u8; 4] = b"NXI1";
/// Version response followed by the eight-byte MCUboot version field.
pub const INFO: &[u8; 4] = b"NXVS";
/// Receiver ready acknowledgement.
pub const READY: &[u8; 4] = b"NXRD";
/// Receiver confirmation that the image bytes were received.
pub const RECEIVED: &[u8; 4] = b"NXOK";
/// Marker after transmitting the complete image.
pub const END: &[u8; 4] = b"DONE";
/// Request to commit the completed upload for trial.
pub const COMMIT: &[u8; 4] = b"CMIT";

/// Decode a big-endian firmware length. Valid lengths are 32 through the supplied maximum, in bytes.
pub fn length(bytes: [u8; 4], maximum: u32) -> io::Result<u32> {
    let size = u32::from_be_bytes(bytes);
    if !(32..=maximum).contains(&size) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(size)
}

fn read<R: Read>(
    io: &mut R,
    mut bytes: &mut [u8],
    check: &mut impl FnMut(&mut R) -> io::Result<()>,
) -> io::Result<()> {
    while !bytes.is_empty() {
        check(io)?;
        match io.read(bytes) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => bytes = &mut bytes[n..],
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
fn write<W: Write>(
    io: &mut W,
    mut bytes: &[u8],
    check: &mut impl FnMut(&mut W) -> io::Result<()>,
) -> io::Result<()> {
    while !bytes.is_empty() {
        check(io)?;
        match io.write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Read the initial operation of an exclusive update session in bounded turns.
pub fn request<T: Read>(
    io: &mut T,
    mut check: impl FnMut(&mut T) -> io::Result<()>,
) -> io::Result<[u8; 4]> {
    let mut command = [0; 4];
    read(io, &mut command, &mut check)?;
    Ok(command)
}

/// Report the already observed confirmed version. The check owns cancellation
/// and a deadline; the reply does not mutate flash or boot state.
pub fn send_version<T: Write>(
    io: &mut T,
    version: [u8; 8],
    mut check: impl FnMut(&mut T) -> io::Result<()>,
) -> io::Result<()> {
    let mut response = [0; 12];
    response[..4].copy_from_slice(INFO);
    response[4..].copy_from_slice(&version);
    write(io, &response, &mut check)?;
    loop {
        check(io)?;
        match io.flush() {
            Ok(()) => return Ok(()),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
    }
}

fn begin<T: Read + Write>(
    io: &mut T,
    maximum: u32,
    check: &mut impl FnMut(&mut T) -> io::Result<()>,
) -> io::Result<u32> {
    let mut ready = [0; 8];
    ready[..4].copy_from_slice(READY);
    ready[4..].copy_from_slice(&maximum.to_be_bytes());
    write(io, &ready, check)?;
    let mut size = [0; 4];
    read(io, &mut size, check)?;
    length(size, maximum)
}

fn finish<T: Read + Write>(
    io: &mut T,
    check: &mut impl FnMut(&mut T) -> io::Result<()>,
) -> io::Result<()> {
    let mut end = [0; 4];
    read(io, &mut end, check)?;
    if &end != END {
        return Err(io::ErrorKind::InvalidData.into());
    }
    write(io, RECEIVED, check)?;
    // The sender must receive the receipt before the connection is retired.
    read(io, &mut end, check)?;
    if &end != COMMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

/// REQUEST has already been consumed. `check` must enforce cancellation and a
/// whole-transfer deadline, refresh authentication leases and yield on retries.
/// RECEIVED acknowledges an image retained in RAM.
pub fn receive<T: Read + Write>(
    io: &mut T,
    maximum: u32,
    mut check: impl FnMut(&mut T) -> io::Result<()>,
) -> io::Result<Vec<u8>> {
    let size = begin(io, maximum, &mut check)? as usize;
    let mut image = Vec::new();
    image
        .try_reserve_exact(size)
        .map_err(|_| io::Error::from(io::ErrorKind::OutOfMemory))?;
    image.resize(size, 0);
    read(io, &mut image, &mut check)?;
    finish(io, &mut check)?;
    Ok(image)
}

struct Payload<'a, T, C> {
    io: &'a mut T,
    check: &'a mut C,
    remaining: usize,
    committed: bool,
    failed: bool,
}

impl<T: Read + Write, C: FnMut(&mut T) -> io::Result<()>> Read for Payload<'_, T, C> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if self.failed {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        if bytes.is_empty() || self.committed {
            return Ok(0);
        }
        let count = bytes.len().min(self.remaining);
        let result = if count == 0 {
            // The boot HAL probes EOF after verifying its final flash write.
            finish(self.io, self.check).and_then(|()| (self.check)(self.io))
        } else {
            read(self.io, &mut bytes[..count], self.check)
        };
        match result {
            Ok(()) => {
                self.remaining -= count;
                self.committed = count == 0;
                Ok(count)
            }
            Err(error) => {
                self.failed = true;
                // Do not let Read::read_exact retry a cancelled check.
                if error.kind() == io::ErrorKind::Interrupted {
                    Err(io::ErrorKind::ConnectionAborted.into())
                } else {
                    Err(error)
                }
            }
        }
    }
}

/// Stream one authenticated upload through an exclusive staging operation.
/// Use a fresh staging owner for each upload. The callback must verify all
/// writes, then probe EOF with a nonempty read (as boot::Control::stage_update
/// does), and propagate any error. The reader delivers at most the announced
/// image, and completes END/RECEIVED/COMMIT at that final probe. A failed
/// handshake therefore fails staging before the boot owner admits a trial.
/// RECEIVED acknowledges verified writes. Boot state, authentication and
/// activation are separate. The caller must qualify simultaneous flash and
/// transport progress on the selected target.
pub fn receive_staged<T: Read + Write>(
    io: &mut T,
    maximum: u32,
    mut check: impl FnMut(&mut T) -> io::Result<()>,
    stage: impl FnOnce(&mut dyn Read, u32) -> io::Result<()>,
) -> io::Result<()> {
    let size = begin(io, maximum, &mut check)?;
    let mut payload = Payload {
        io,
        check: &mut check,
        remaining: size as usize,
        committed: false,
        failed: false,
    };
    stage(&mut payload, size)?;
    if !payload.committed || payload.failed {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Transport {
        input: io::Cursor<Vec<u8>>,
        output: Vec<u8>,
        calls: usize,
    }
    impl Read for Transport {
        fn read(&mut self, data: &mut [u8]) -> io::Result<usize> {
            self.calls += 1;
            if self.calls % 2 == 1 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let n = data.len().min(7);
            self.input.read(&mut data[..n])
        }
    }
    impl Write for Transport {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.calls += 1;
            if self.calls % 2 == 1 {
                return Err(io::ErrorKind::Interrupted.into());
            }
            self.output.write(&data[..data.len().min(3)])
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    fn stage(source: &mut dyn Read, size: u32) -> io::Result<()> {
        let mut scratch = [0; 32];
        let mut offset = 0;
        while offset < size {
            let count = ((size - offset) as usize).min(scratch.len());
            source.read_exact(&mut scratch[..count])?;
            for (index, byte) in scratch[..count].iter().enumerate() {
                assert_eq!(*byte, ((offset as usize + index) % 251) as u8);
            }
            offset += count as u32;
        }
        assert_eq!(source.read(&mut scratch)?, 0);
        assert_eq!(source.read(&mut scratch)?, 0);
        Ok(())
    }

    fn staged_transport(size: u32) -> Transport {
        let mut input = size.to_be_bytes().to_vec();
        input.extend((0..size).map(|index| (index % 251) as u8));
        input.extend(END);
        input.extend(COMMIT);
        Transport {
            input: io::Cursor::new(input),
            output: vec![],
            calls: 0,
        }
    }

    #[test]
    fn staged_delivery_completes_handshake_at_verified_eof() {
        let mut io = staged_transport(1025);
        receive_staged(&mut io, 2048, |_| Ok(()), stage).unwrap();
        assert_eq!(io.input.position(), io.input.get_ref().len() as u64);
        assert_eq!(&io.output[..4], READY);
        assert_eq!(&io.output[8..], RECEIVED);
    }

    #[test]
    fn staged_failure_never_acknowledges_partial_data() {
        let mut truncated = staged_transport(64);
        truncated.input.get_mut().truncate(47);
        let mut bad_commit = staged_transport(64);
        *bad_commit.input.get_mut().last_mut().unwrap() = b'X';
        for (mut io, completed) in [(truncated, false), (bad_commit, true)] {
            let result = receive_staged(&mut io, 128, |_| Ok(()), stage);
            assert!(result.is_err());
            assert_eq!(io.output.ends_with(RECEIVED), completed);
        }

        let mut io = staged_transport(64);
        let incomplete = receive_staged(
            &mut io,
            128,
            |_| Ok(()),
            |reader, _| {
                reader.read_exact(&mut [0; 64])?;
                assert_eq!(reader.read(&mut [])?, 0);
                Ok(()) // Missing the required nonempty EOF probe.
            },
        );
        assert!(incomplete.is_err());
        assert!(!io.output.ends_with(RECEIVED));

        let mut io = staged_transport(64);
        let active = std::cell::Cell::new(false);
        let cancelled = receive_staged(
            &mut io,
            128,
            |_| {
                if active.get() {
                    Err(io::ErrorKind::Interrupted.into())
                } else {
                    Ok(())
                }
            },
            |source, size| {
                active.set(true);
                stage(source, size)
            },
        );
        assert_eq!(
            cancelled.unwrap_err().kind(),
            io::ErrorKind::ConnectionAborted
        );
        assert!(!io.output.ends_with(RECEIVED));
    }

    #[test]
    fn exact_delivery_bounds_truncation_and_cancellation() {
        let frame = [32u32.to_be_bytes().as_slice(), &[42; 32], END, COMMIT].concat();
        let mut malformed = frame.clone();
        *malformed.last_mut().unwrap() = b'X';
        for input in [
            frame.clone(),
            malformed,
            frame[..frame.len() - 1].to_vec(),
            [33u32.to_be_bytes().as_slice(), &[0; 32], END].concat(),
            [31u32.to_be_bytes().as_slice(), &[0; 31], END].concat(),
        ] {
            let mut io = Transport {
                input: io::Cursor::new(input.clone()),
                output: vec![],
                calls: 0,
            };
            let result = receive(&mut io, 32, |_| Ok(()));
            assert_eq!(result.is_ok(), input == frame);
            if input == frame {
                assert!(io.output.ends_with(RECEIVED));
            }
            if let Ok(image) = result {
                assert_eq!(image, [42; 32]);
            }
        }
        let mut io = Transport {
            input: io::Cursor::new(frame),
            output: vec![],
            calls: 0,
        };
        assert_eq!(
            receive(&mut io, 32, |_| Err(io::ErrorKind::TimedOut.into()))
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        assert!(io.output.is_empty());
    }
}
