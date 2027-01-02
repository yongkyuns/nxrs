//! Bounded inactive-slot staging precedes joined retirement and trial admission.
use std::io::{self, Read, Write};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

/// An exclusive staged image. The staging operation consumes and verifies
/// exactly the announced bytes, then probes EOF before returning its owner.
pub trait StagedImage: Sized + Send + 'static {
    /// Verify storage before probing EOF, which completes upload admission.
    fn stage(source: &mut dyn Read, length: u32) -> io::Result<Self>;
}

impl StagedImage for boot::Staged {
    fn stage(source: &mut dyn Read, length: u32) -> io::Result<Self> {
        boot::stage(source, length).map_err(io::Error::from)
    }
}

/// Shared admission and staged-image ownership for one camera update.
pub struct Update<S = boot::Staged> {
    upload: firmware_update::Upload<S>,
    version: Option<[u8; 8]>,
    reboot: Arc<AtomicBool>,
}

impl<S> Clone for Update<S> {
    fn clone(&self) -> Self {
        Self {
            upload: self.upload.clone(),
            version: self.version,
            reboot: Arc::clone(&self.reboot),
        }
    }
}

impl<S: StagedImage> Update<S> {
    /// Create an upload owner using the selected staging implementation.
    pub fn with_staging(maximum: u32, timeout: Duration) -> Result<Self, crate::Error> {
        firmware_update::Upload::new(maximum, timeout)
            .map(|upload| Self {
                upload,
                version: None,
                reboot: Arc::new(AtomicBool::new(false)),
            })
            .map_err(|_| crate::Error::Tls(tls::Error::InvalidInput))
    }
    pub fn reboot_requested(&self) -> bool {
        self.reboot.load(Ordering::Acquire)
    }
    pub(crate) fn request_reboot(&self) {
        self.reboot.store(true, Ordering::Release);
    }
    pub fn ready(&self) -> bool {
        self.upload.ready()
    }
    pub fn renew(self) -> Result<Self, crate::Error> {
        self.upload
            .renew()
            .map(|upload| Self {
                upload,
                version: self.version,
                reboot: self.reboot,
            })
            .map_err(|_| crate::Error::Tls(tls::Error::Busy))
    }
    pub(crate) fn receive<T: Read + Write>(
        &self,
        connection: &mut T,
        check: impl FnMut(&mut T, Instant, bool) -> io::Result<()>,
    ) -> io::Result<()> {
        self.upload.receive(connection, check, S::stage)
    }
    pub fn with_version(mut self, version: [u8; 8]) -> Self {
        self.version = Some(version);
        self
    }
    pub(crate) fn version(&self) -> Option<[u8; 8]> {
        self.version
    }
}

impl Update<boot::Staged> {
    /// Create an upload owner for the configured native boot controller.
    pub fn new(maximum: u32, timeout: Duration) -> Result<Self, crate::Error> {
        Self::with_staging(maximum, timeout)
    }

    /// Retain the staged boot owner across joined receiver retirement. Only
    /// trial metadata is written after the radio has been quiesced.
    pub fn activate(
        self,
        quiet: &mut impl wifi::QuiescenceControl,
    ) -> Result<boot::Staged, crate::startup::Error> {
        use crate::startup::Error;
        let mut staged = self.upload.into_staged().map_err(|error| {
            Error::Boot(match error.kind() {
                io::ErrorKind::WouldBlock => boot::DeviceError::Busy,
                io::ErrorKind::InvalidInput => boot::DeviceError::InvalidInput,
                _ => boot::DeviceError::Io,
            })
        })?;
        admit(quiet, || staged.request_trial())?;
        Ok(staged)
    }
}

fn admit(
    quiet: &mut impl wifi::QuiescenceControl,
    request_trial: impl FnOnce() -> Result<(), boot::DeviceError>,
) -> Result<(), crate::startup::Error> {
    use crate::startup::Error;
    quiet.quiesce().map_err(Error::Wifi)?;
    let result = request_trial().map_err(Error::Boot);
    let resumed = quiet.resume().map_err(Error::Wifi);
    result?;
    resumed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    struct Quiet(Rc<RefCell<Vec<&'static str>>>, &'static str);
    impl wifi::QuiescenceControl for Quiet {
        fn quiesce(&mut self) -> Result<(), wifi::Error> {
            self.0.borrow_mut().push("quiet");
            if self.1 == "quiet" {
                Err(wifi::Error::Io)
            } else {
                Ok(())
            }
        }
        fn resume(&mut self) -> Result<(), wifi::Error> {
            self.0.borrow_mut().push("resume");
            if self.1 == "resume" {
                Err(wifi::Error::Io)
            } else {
                Ok(())
            }
        }
    }
    #[test]
    fn reboot_request_survives_cloning_and_receiver_renewal() {
        struct Fixture;
        impl StagedImage for Fixture {
            fn stage(_: &mut dyn Read, _: u32) -> io::Result<Self> {
                Err(io::ErrorKind::Unsupported.into())
            }
        }
        let owner = Update::<Fixture>::with_staging(1024, Duration::from_secs(1)).unwrap();
        let receiver = owner.clone();
        assert!(!owner.reboot_requested());
        receiver.request_reboot();
        assert!(owner.reboot_requested());
        drop(receiver);
        assert!(owner.renew().unwrap().reboot_requested());
    }

    #[test]
    fn trial_admission_preserves_quiescence_and_failure_ordering() {
        for (fault, expected) in [
            ("", vec!["quiet", "trial", "resume"]),
            ("quiet", vec!["quiet"]),
            ("trial", vec!["quiet", "trial", "resume"]),
            ("resume", vec!["quiet", "trial", "resume"]),
        ] {
            let trace = Rc::new(RefCell::new(Vec::new()));
            let mut quiet = Quiet(trace.clone(), fault);
            let result = admit(&mut quiet, || {
                trace.borrow_mut().push("trial");
                if fault == "trial" {
                    Err(boot::DeviceError::Io)
                } else {
                    Ok(())
                }
            });
            assert_eq!(result.is_ok(), fault.is_empty());
            assert_eq!(*trace.borrow(), expected);
        }
    }
}
