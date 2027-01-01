//! Bounded RAM delivery precedes joined retirement and inactive-slot writes.
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Update {
    upload: firmware_update::Upload,
    version: Option<[u8; 8]>,
}

impl Update {
    pub fn new(maximum: u32, timeout: Duration) -> Result<Self, crate::Error> {
        firmware_update::Upload::new(maximum, timeout)
            .map(|upload| Self {
                upload,
                version: None,
            })
            .map_err(|_| crate::Error::Tls(tls::Error::InvalidInput))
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
            })
            .map_err(|_| crate::Error::Tls(tls::Error::Busy))
    }
    pub(crate) fn receive<T: Read + Write>(
        &self,
        connection: &mut T,
        check: impl FnMut(&mut T, Instant, bool) -> io::Result<()>,
    ) -> io::Result<()> {
        self.upload.receive(connection, check)
    }
    pub fn with_version(mut self, version: [u8; 8]) -> Self {
        self.version = Some(version);
        self
    }
    pub(crate) fn version(&self) -> Option<[u8; 8]> {
        self.version
    }
    /// All receiver clones must have been dropped after joined retirement.
    /// Keeping a live TLS owner makes this fail before any flash operation.
    pub fn stage(
        self,
        boot: &mut impl boot::Control,
        quiet: &mut impl wifi::QuiescenceControl,
    ) -> Result<(), crate::startup::Error> {
        use crate::startup::Error;
        let image = self.upload.into_image().map_err(|error| {
            Error::Boot(match error.kind() {
                io::ErrorKind::WouldBlock => boot::DeviceError::Busy,
                io::ErrorKind::InvalidInput => boot::DeviceError::InvalidInput,
                _ => boot::DeviceError::Io,
            })
        })?;
        if boot.state().map_err(Error::Boot)? != boot::State::Stable {
            return Err(Error::Boot(boot::DeviceError::Busy));
        }
        quiet.quiesce().map_err(Error::Wifi)?;
        let result = boot.stage_trial(&image).map_err(Error::Boot);
        let resumed = quiet.resume().map_err(Error::Wifi);
        result?;
        resumed?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use boot::{Control, DeviceError, State};
    use std::{cell::RefCell, rc::Rc};
    struct Boot(State, Rc<RefCell<Vec<&'static str>>>, &'static str);
    impl Control for Boot {
        fn state(&mut self) -> Result<State, DeviceError> {
            Ok(self.0)
        }
        fn stage_update(
            &mut self,
            source: &mut dyn std::io::Read,
            length: u32,
        ) -> Result<(), DeviceError> {
            self.1.borrow_mut().push("stage");
            let mut image = Vec::new();
            source.read_to_end(&mut image).unwrap();
            assert_eq!(image, [42; 32]);
            assert_eq!(length, 32);
            if self.2 == "stage" {
                Err(DeviceError::Io)
            } else {
                Ok(())
            }
        }
        fn request_trial(&mut self) -> Result<(), DeviceError> {
            self.1.borrow_mut().push("trial");
            if self.2 == "trial" {
                return Err(DeviceError::Io);
            }
            self.0 = State::Pending;
            Ok(())
        }
        fn confirm(&mut self) -> Result<(), DeviceError> {
            panic!("no confirmation during staging")
        }
    }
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
    fn joined_receiver_quiescence_and_failure_ordering() {
        for (fault, expected) in [
            ("", vec!["quiet", "stage", "trial", "resume"]),
            ("quiet", vec!["quiet"]),
            ("stage", vec!["quiet", "stage", "resume"]),
            ("trial", vec!["quiet", "stage", "trial", "resume"]),
            ("resume", vec!["quiet", "stage", "trial", "resume"]),
        ] {
            let trace = Rc::new(RefCell::new(Vec::new()));
            let mut boot = Boot(State::Stable, trace.clone(), fault);
            let mut quiet = Quiet(trace.clone(), fault);
            let update = Update::new(32, Duration::from_secs(1)).unwrap();
            assert!(!update.ready());
            let receiver = update.clone();
            assert!(update.renew().is_err());
            let update = receiver.renew().unwrap();
            struct Peer {
                input: io::Cursor<Vec<u8>>,
            }
            impl Read for Peer {
                fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                    self.input.read(bytes)
                }
            }
            impl Write for Peer {
                fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                    Ok(bytes.len())
                }
                fn flush(&mut self) -> io::Result<()> {
                    Ok(())
                }
            }
            let mut input = 32_u32.to_be_bytes().to_vec();
            input.extend([42; 32]);
            input.extend(firmware_update::END);
            input.extend(firmware_update::COMMIT);
            update
                .receive(
                    &mut Peer {
                        input: io::Cursor::new(input),
                    },
                    |_, _, _| Ok(()),
                )
                .unwrap();
            assert!(update.ready());
            assert!(update.clone().stage(&mut boot, &mut quiet).is_err());
            assert!(trace.borrow().is_empty()); // A retained receiver prevents all flash operations.
            assert_eq!(
                update.stage(&mut boot, &mut quiet).is_ok(),
                fault.is_empty()
            );
            assert_eq!(*trace.borrow(), expected);
        }
    }
}
