//! One bounded upload admission, shared between the authenticated receiver and
//! the application owner that retires resources before activating the staged image.
use std::io::{self, Read, Write};
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

const EMPTY: u8 = 0;
const RECEIVING: u8 = 1;
const READY: u8 = 2;

/// Shared admission for one authenticated firmware upload and its staged image.
pub struct Upload<S>(Arc<Shared<S>>);
struct Shared<S> {
    state: AtomicU8,
    staged: Mutex<Option<S>>,
    maximum: u32,
    timeout: Duration,
}

impl<S> Clone for Upload<S> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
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

impl<S> Upload<S> {
    /// Reserve only the admission and staged owner mailbox. The receiver
    /// streams into the supplied staging operation with bounded workspace.
    pub fn new(maximum: u32, timeout: Duration) -> io::Result<Self> {
        if maximum < 32 || timeout.is_zero() || timeout > Duration::from_secs(900) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let shared = Arc::new(Shared {
            state: AtomicU8::new(EMPTY),
            staged: Mutex::new(None),
            maximum,
            timeout,
        });
        // Some standard-library mutex providers initialize storage on their
        // first lock. Establish it during setup, before admitting an upload.
        {
            let _initial = shared.staged.lock().map_err(|_| io::ErrorKind::Other)?;
        }
        Ok(Self(shared))
    }

    /// Whether a verified staged image is waiting for the application owner.
    pub fn ready(&self) -> bool {
        self.0.state.load(Ordering::Acquire) == READY
    }

    /// REQUEST has already been consumed. Only one authenticated receiver may
    /// stage an image. A failed transfer releases admission and the staging
    /// owner. The check owns cancellation, authentication and transport waits.
    #[inline(never)]
    pub fn receive<T: Read + Write>(
        &self,
        io: &mut T,
        mut check: impl FnMut(&mut T, Instant, bool) -> io::Result<()>,
        stage: impl FnOnce(&mut dyn Read, u32) -> io::Result<S>,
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
        let staged = super::receive_staged(
            &mut progress,
            self.0.maximum,
            |progress| {
                if Instant::now() >= deadline || progress.last.elapsed() >= Duration::from_secs(15)
                {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                check(progress.io, deadline, progress.stalled)?;
                if Instant::now() >= deadline {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                Ok(())
            },
            stage,
        )?;
        *self.0.staged.lock().map_err(|_| io::ErrorKind::Other)? = Some(staged);
        self.0.state.store(READY, Ordering::Release);
        Ok(())
    }

    /// All receiver handles must have retired before activation can begin.
    pub fn into_staged(self) -> io::Result<S> {
        let shared = Arc::try_unwrap(self.0).map_err(|_| io::ErrorKind::WouldBlock)?;
        if shared.state.load(Ordering::Acquire) != READY {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        shared
            .staged
            .into_inner()
            .map_err(|_| io::ErrorKind::Other)?
            .ok_or_else(|| io::ErrorKind::InvalidInput.into())
    }

    /// Reuse an empty mailbox after joined receiver retirement. A committed
    /// owner can only be taken through `into_staged`.
    pub fn renew(mut self) -> io::Result<Self> {
        let shared = Arc::get_mut(&mut self.0).ok_or(io::ErrorKind::WouldBlock)?;
        if shared.state.load(Ordering::Acquire) != EMPTY {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(self)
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
    fn stage(source: &mut dyn Read, length: u32) -> io::Result<u32> {
        assert_eq!(length, 32);
        let mut block = [0; 32];
        source.read_exact(&mut block)?;
        assert_eq!(block, [42; 32]);
        assert_eq!(source.read(&mut block)?, 0);
        Ok(length)
    }

    #[test]
    fn interrupted_receipt_releases_admission_and_staged_owner_requires_join() {
        let upload = Upload::new(32, Duration::from_secs(1)).unwrap();
        let receiver = upload.clone();
        assert!(receiver
            .receive(&mut peer(false), |_, _, _| Ok(()), stage)
            .is_err());
        assert!(!upload.ready());
        receiver
            .receive(&mut peer(true), |_, _, _| Ok(()), stage)
            .unwrap();
        assert!(upload.ready());
        assert_eq!(
            upload.clone().into_staged().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert!(receiver
            .receive(&mut peer(true), |_, _, _| Ok(()), stage)
            .is_err());
        drop(receiver);
        assert_eq!(upload.into_staged().unwrap(), 32);
    }
}
