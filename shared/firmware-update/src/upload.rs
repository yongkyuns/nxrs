//! One bounded RAM upload, shared between the authenticated receiver and the
//! application owner that retires its resources before staging.
use std::io::{self, Read, Write};
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

const EMPTY: u8 = 0;
const RECEIVING: u8 = 1;
const READY: u8 = 2;

#[derive(Clone)]
pub struct Upload(Arc<Shared>);
struct Shared {
    state: AtomicU8,
    image: Mutex<Option<Vec<u8>>>,
    maximum: u32,
    timeout: Duration,
}

struct Progress<'a, T> {
    io: &'a mut T,
    last: Instant,
    stalled: bool,
}
impl<T: Read> Read for Progress<'_, T> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let result = self.io.read(bytes);
        self.record(&result);
        result
    }
}
impl<T: Write> Write for Progress<'_, T> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let result = self.io.write(bytes);
        self.record(&result);
        result
    }
    fn flush(&mut self) -> io::Result<()> {
        self.io.flush()
    }
}

impl<T> Progress<'_, T> {
    fn record(&mut self, result: &io::Result<usize>) {
        self.stalled = matches!(result, Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted));
        if result.as_ref().is_ok_and(|count| *count != 0) {
            self.last = Instant::now();
        }
    }
}

impl Upload {
    /// Allocate only the mailbox. The admitted image is allocated once, to its
    /// validated length, during a maintenance upload.
    pub fn new(maximum: u32, timeout: Duration) -> io::Result<Self> {
        if maximum < 32 || timeout.is_zero() || timeout > Duration::from_secs(900) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self(Arc::new(Shared {
            state: AtomicU8::new(EMPTY),
            image: Mutex::new(None),
            maximum,
            timeout,
        })))
    }

    pub fn ready(&self) -> bool {
        self.0.state.load(Ordering::Acquire) == READY
    }

    /// REQUEST has already been consumed. Only one authenticated receiver may
    /// own the upload. A failed transfer releases admission and its buffer.
    /// The check supplies cancellation, authentication refresh and transport
    /// readiness. Its final argument indicates that the last I/O would block;
    /// wait only on those turns rather than delaying every successful read.
    #[inline(never)]
    pub fn receive<T: Read + Write>(
        &self,
        io: &mut T,
        mut check: impl FnMut(&mut T, Instant, bool) -> io::Result<()>,
    ) -> io::Result<()> {
        self.0
            .state
            .compare_exchange(EMPTY, RECEIVING, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| io::ErrorKind::WouldBlock)?;
        struct Admission<'a>(&'a AtomicU8);
        impl Drop for Admission<'_> {
            fn drop(&mut self) {
                let _ =
                    self.0
                        .compare_exchange(RECEIVING, EMPTY, Ordering::AcqRel, Ordering::Acquire);
            }
        }
        let _admission = Admission(&self.0.state);
        let deadline = Instant::now() + self.0.timeout;
        let mut progress = Progress {
            io,
            last: Instant::now(),
            stalled: false,
        };
        let image = super::receive(&mut progress, self.0.maximum, |progress| {
            if Instant::now() >= deadline || progress.last.elapsed() >= Duration::from_secs(15) {
                return Err(io::ErrorKind::TimedOut.into());
            }
            check(progress.io, deadline, progress.stalled)?;
            if Instant::now() >= deadline {
                return Err(io::ErrorKind::TimedOut.into());
            }
            Ok(())
        })?;
        *self.0.image.lock().map_err(|_| io::ErrorKind::Other)? = Some(image);
        self.0.state.store(READY, Ordering::Release);
        Ok(())
    }

    /// All receiver handles must have retired before the image can be taken.
    pub fn into_image(self) -> io::Result<Vec<u8>> {
        let shared = Arc::try_unwrap(self.0).map_err(|_| io::ErrorKind::WouldBlock)?;
        if shared.state.load(Ordering::Acquire) != READY {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        shared
            .image
            .into_inner()
            .map_err(|_| io::ErrorKind::Other)?
            .ok_or_else(|| io::ErrorKind::InvalidInput.into())
    }

    /// Renew the mailbox only after joined retirement, preserving a committed
    /// upload even when the owning application needs to restart a session.
    pub fn renew(self) -> io::Result<Self> {
        let shared = Arc::try_unwrap(self.0).map_err(|_| io::ErrorKind::WouldBlock)?;
        if shared.state.load(Ordering::Acquire) != EMPTY {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Self::new(shared.maximum, shared.timeout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Peer {
        input: io::Cursor<Vec<u8>>,
        output: Vec<u8>,
    }
    impl Read for Peer {
        fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
            self.input.read(bytes)
        }
    }
    impl Write for Peer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.output.write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    fn peer(commit: bool) -> Peer {
        let mut input = 32_u32.to_be_bytes().to_vec();
        input.extend([42; 32]);
        input.extend(super::super::END);
        if commit {
            input.extend(super::super::COMMIT);
        }
        Peer {
            input: io::Cursor::new(input),
            output: Vec::new(),
        }
    }

    #[test]
    fn interrupted_receipt_releases_admission_and_committed_image_requires_join() {
        let upload = Upload::new(32, Duration::from_secs(1)).unwrap();
        let receiver = upload.clone();
        assert!(receiver
            .receive(&mut peer(false), |_, _, _| Ok(()))
            .is_err());
        assert!(!upload.ready());
        receiver.receive(&mut peer(true), |_, _, _| Ok(())).unwrap();
        assert!(upload.ready());
        assert_eq!(
            upload.clone().into_image().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert!(receiver.receive(&mut peer(true), |_, _, _| Ok(())).is_err());
        drop(receiver);
        assert_eq!(upload.into_image().unwrap(), [42; 32]);
    }
}
