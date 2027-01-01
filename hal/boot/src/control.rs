//! Shared admission and sticky failure handling; no platform selection or I/O.
use crate::{Control, DeviceError, ImageVersion, State};

pub(crate) trait Backend {
    fn reboot(&mut self) -> Result<core::convert::Infallible, DeviceError> {
        Err(DeviceError::Unsupported)
    }
    fn current_version(&mut self) -> Result<ImageVersion, DeviceError> {
        Err(DeviceError::Unsupported)
    }
    fn update_capacity(&mut self) -> Result<u32, DeviceError>;
    /// Stage and verify the exact image with the selected storage mechanism.
    /// Probe EOF after verified writes so the receiver can finish its commit
    /// handshake. Propagate failure without admitting a trial.
    fn stage_update(
        &mut self,
        source: &mut dyn std::io::Read,
        length: u32,
    ) -> Result<(), DeviceError>;
    fn state(&mut self) -> Result<State, DeviceError>;
    fn request_trial(&mut self) -> Result<(), DeviceError>;
    fn confirm(&mut self) -> Result<(), DeviceError>;
}

pub(crate) struct Owner<B> {
    backend: B,
    fault: Option<DeviceError>,
    staged: bool,
}

impl<B: Backend> Owner<B> {
    pub(crate) fn new(backend: B) -> Result<Self, DeviceError> {
        let mut owner = Self {
            backend,
            fault: None,
            staged: false,
        };
        owner.state()?;
        Ok(owner)
    }

    fn transition(
        &mut self,
        from: State,
        to: State,
        operation: fn(&mut B) -> Result<(), DeviceError>,
    ) -> Result<(), DeviceError> {
        if self.state()? != from {
            return Err(DeviceError::Busy);
        }
        if let Err(error) = operation(&mut self.backend) {
            self.fault = Some(error);
            return Err(error);
        }
        if self.state()? != to {
            self.fault = Some(DeviceError::InvalidState);
            return Err(DeviceError::InvalidState);
        }
        Ok(())
    }
}

impl<B: Backend> Control for Owner<B> {
    fn reboot(&mut self) -> Result<core::convert::Infallible, DeviceError> {
        if self.state()? != State::Pending {
            return Err(DeviceError::Busy);
        }
        self.backend.reboot()
    }
    fn reboot_confirmed(&mut self) -> Result<core::convert::Infallible, DeviceError> {
        if self.state()? != State::Stable {
            return Err(DeviceError::Busy);
        }
        self.backend.reboot()
    }
    fn current_version(&mut self) -> Result<ImageVersion, DeviceError> {
        self.state()?;
        self.backend.current_version()
    }
    fn update_capacity(&mut self) -> Result<u32, DeviceError> {
        self.state()?;
        self.backend.update_capacity()
    }
    fn stage_update(
        &mut self,
        source: &mut dyn std::io::Read,
        length: u32,
    ) -> Result<(), DeviceError> {
        if self.state()? != State::Stable {
            return Err(DeviceError::Busy);
        }
        self.staged = false;
        // Also retain failure if the caller's reader unwinds mid-operation.
        self.fault = Some(DeviceError::Io);
        let result = self.backend.stage_update(source, length);
        self.fault = result.err();
        result?;
        if self.state()? != State::Stable {
            self.fault = Some(DeviceError::InvalidState);
            return Err(DeviceError::InvalidState);
        }
        self.staged = true;
        Ok(())
    }
    fn state(&mut self) -> Result<State, DeviceError> {
        if let Some(error) = self.fault {
            return Err(error);
        }
        let result = self.backend.state();
        if let Err(error) = result {
            self.fault = Some(error);
        }
        result
    }

    fn request_trial(&mut self) -> Result<(), DeviceError> {
        if !self.staged {
            return Err(match self.state()? {
                State::Stable => DeviceError::InvalidState,
                _ => DeviceError::Busy,
            });
        }
        self.staged = false;
        self.transition(State::Stable, State::Pending, B::request_trial)
    }

    fn confirm(&mut self) -> Result<(), DeviceError> {
        self.transition(State::Trial, State::Stable, B::confirm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_staging_uses_the_same_boot_admission() {
        use std::fs::{File, OpenOptions};
        use std::io::{Read, Seek, SeekFrom, Write};

        struct FileBackend {
            image: File,
            state: State,
        }
        impl Backend for FileBackend {
            fn update_capacity(&mut self) -> Result<u32, DeviceError> {
                Ok(32)
            }
            fn stage_update(
                &mut self,
                source: &mut dyn Read,
                length: u32,
            ) -> Result<(), DeviceError> {
                if length != 32 {
                    return Err(DeviceError::Capacity);
                }
                let mut data = [0; 32];
                source.read_exact(&mut data).map_err(|_| DeviceError::Io)?;
                self.image
                    .seek(SeekFrom::Start(0))
                    .map_err(|_| DeviceError::Io)?;
                self.image.write_all(&data).map_err(|_| DeviceError::Io)?;
                self.image.sync_all().map_err(|_| DeviceError::Io)?;
                self.image
                    .seek(SeekFrom::Start(0))
                    .map_err(|_| DeviceError::Io)?;
                let mut verified = [0; 32];
                self.image
                    .read_exact(&mut verified)
                    .map_err(|_| DeviceError::Io)?;
                if verified != data || source.read(&mut [0]).map_err(|_| DeviceError::Io)? != 0 {
                    return Err(DeviceError::Io);
                }
                Ok(())
            }
            fn state(&mut self) -> Result<State, DeviceError> {
                Ok(self.state)
            }
            fn request_trial(&mut self) -> Result<(), DeviceError> {
                self.state = State::Pending;
                Ok(())
            }
            fn confirm(&mut self) -> Result<(), DeviceError> {
                Err(DeviceError::Unsupported)
            }
        }
        struct Temporary(std::path::PathBuf);
        impl Drop for Temporary {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let temporary = Temporary(std::env::temp_dir().join(format!(
            "nxrs-boot-image-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        )));
        let image = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&temporary.0)
            .unwrap();
        let mut control = Owner::new(FileBackend {
            image,
            state: State::Stable,
        })
        .unwrap();
        assert_eq!(control.update_capacity(), Ok(32));
        assert_eq!(control.request_trial(), Err(DeviceError::InvalidState));
        control.stage_update(&mut &[0x39; 32][..], 32).unwrap();
        assert_eq!(control.state(), Ok(State::Stable));
        control.request_trial().unwrap();
        assert_eq!(control.state(), Ok(State::Pending));
        assert_eq!(std::fs::read(&temporary.0).unwrap(), [0x39; 32]);
    }
    #[test]
    fn capacity_query_does_not_stage_or_transition() {
        let mut control = owner(State::Stable);
        let capacity = control.update_capacity().unwrap();
        assert!(capacity > 0);
        assert_eq!(control.state(), Ok(State::Stable));
        // The fixture counts slot acquisitions; no request/confirmation occurs.
        assert_eq!(control.backend.writes, 1);
        control.backend.failure = Some(DeviceError::Io);
        assert_eq!(control.update_capacity(), Err(DeviceError::Io));
        assert_eq!(control.state(), Ok(State::Stable));
    }
    #[test]
    fn reset_requires_the_requested_boot_state() {
        let mut owner = Owner::new(Fake {
            state: State::Stable,
            failure: None,
            writes: 0,
            ignore: false,
        })
        .unwrap();
        assert_eq!(owner.reboot(), Err(DeviceError::Busy));
        assert_eq!(owner.reboot_confirmed(), Err(DeviceError::Unsupported));
        owner.stage_update(&mut &[0; 32][..], 32).unwrap();
        owner.request_trial().unwrap();
        assert_eq!(owner.reboot(), Err(DeviceError::Unsupported));
        assert_eq!(owner.reboot_confirmed(), Err(DeviceError::Busy));
        owner.backend.state = State::Trial;
        assert_eq!(owner.reboot_confirmed(), Err(DeviceError::Busy));
        owner.confirm().unwrap();
        assert_eq!(owner.reboot_confirmed(), Err(DeviceError::Unsupported));
    }
    struct Fake {
        state: State,
        failure: Option<DeviceError>,
        writes: u8,
        ignore: bool,
    }
    impl Fake {
        fn secondary(&mut self) -> Result<crate::staging::tests::Memory, DeviceError> {
            self.writes += 1;
            if let Some(error) = self.failure {
                return Err(error);
            }
            Ok(crate::staging::tests::Memory::new())
        }
    }
    impl Backend for Fake {
        fn update_capacity(&mut self) -> Result<u32, DeviceError> {
            use flash::Partition;
            crate::staging::payload_capacity(
                self.secondary()?.geometry(),
                crate::staging::tests::TRAILER_BYTES,
            )
        }
        fn stage_update(
            &mut self,
            source: &mut dyn std::io::Read,
            length: u32,
        ) -> Result<(), DeviceError> {
            crate::staging::copy(
                &mut self.secondary()?,
                crate::staging::tests::TRAILER_BYTES,
                source,
                length,
            )
        }
        fn state(&mut self) -> Result<State, DeviceError> {
            Ok(self.state)
        }
        fn request_trial(&mut self) -> Result<(), DeviceError> {
            self.writes += 1;
            if let Some(e) = self.failure {
                return Err(e);
            }
            if !self.ignore {
                self.state = State::Pending;
            }
            Ok(())
        }
        fn confirm(&mut self) -> Result<(), DeviceError> {
            self.writes += 1;
            self.state = State::Stable;
            Ok(())
        }
    }
    fn owner(state: State) -> Owner<Fake> {
        Owner::new(Fake {
            state,
            failure: None,
            writes: 0,
            ignore: false,
        })
        .unwrap()
    }
    #[test]
    fn authenticated_upload_stages_before_separate_trial_admission() {
        use std::io::{self, Read, Write};

        struct Upload<'a> {
            input: &'a [u8],
            output: [u8; 12],
            sent: usize,
        }
        impl Read for Upload<'_> {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
                self.input.read(bytes)
            }
        }
        impl Write for Upload<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                let count = (&mut self.output[self.sent..]).write(bytes)?;
                self.sent += count;
                Ok(count)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        for commit in [*firmware_update::COMMIT, *b"FAIL"] {
            let mut control = owner(State::Stable);
            let capacity = control.update_capacity().unwrap();
            let mut input = [0x39; 269];
            input[..4].copy_from_slice(&257u32.to_be_bytes());
            input[261..265].copy_from_slice(firmware_update::END);
            input[265..].copy_from_slice(&commit);
            let mut transport = Upload {
                input: &input,
                output: [0; 12],
                sent: 0,
            };
            let result = firmware_update::receive_staged(
                &mut transport,
                capacity,
                |_| Ok(()),
                |reader, length| {
                    control
                        .stage_update(reader, length)
                        .map_err(|_| io::ErrorKind::Other.into())
                },
            );
            assert_eq!(transport.sent, 12);
            assert!(transport.input.is_empty());
            assert_eq!(&transport.output[8..], firmware_update::RECEIVED);
            if &commit == firmware_update::COMMIT {
                result.unwrap();
                assert_eq!(control.state(), Ok(State::Stable));
                control.request_trial().unwrap();
                assert_eq!(control.state(), Ok(State::Pending));
            } else {
                assert!(result.is_err());
                assert_eq!(control.request_trial(), Err(DeviceError::Io));
                let mut reopened = Owner::new(control.backend).unwrap();
                assert_eq!(reopened.request_trial(), Err(DeviceError::InvalidState));
            }
        }
    }
    #[test]
    fn reopening_requires_a_fresh_successful_stage() {
        let mut control = owner(State::Stable);
        assert_eq!(control.request_trial(), Err(DeviceError::InvalidState));
        assert_eq!(control.backend.writes, 0);
        control.stage_update(&mut &[0; 32][..], 32).unwrap();
        let backend = control.backend;
        let mut reopened = Owner::new(backend).unwrap();
        assert_eq!(reopened.request_trial(), Err(DeviceError::InvalidState));
        assert_eq!(reopened.backend.writes, 1);
        reopened.stage_update(&mut &[0; 32][..], 32).unwrap();
        // A failed second stage must invalidate the earlier successful stage.
        assert_eq!(
            reopened.stage_update(&mut &[0; 300][..], 512),
            Err(DeviceError::Io)
        );
        assert_eq!(reopened.request_trial(), Err(DeviceError::Io));
        let mut recovered = Owner::new(reopened.backend).unwrap();
        assert_eq!(recovered.state(), Ok(State::Stable));
        assert_eq!(recovered.request_trial(), Err(DeviceError::InvalidState));
        recovered.stage_update(&mut &[0; 32][..], 32).unwrap();
        recovered.request_trial().unwrap();
        assert_eq!(recovered.state(), Ok(State::Pending));
    }
    #[test]
    fn trial_request_and_health_confirmation_have_separate_admission() {
        let mut control = owner(State::Stable);
        assert_eq!(control.confirm(), Err(DeviceError::Busy));
        assert_eq!(control.backend.writes, 0);
        control.stage_update(&mut &[0; 32][..], 32).unwrap();
        control.request_trial().unwrap();
        assert_eq!(control.state(), Ok(State::Pending));
        assert_eq!(control.request_trial(), Err(DeviceError::Busy));
        assert_eq!(control.confirm(), Err(DeviceError::Busy));
        assert_eq!(control.backend.writes, 2);
        let mut control = owner(State::Trial);
        assert_eq!(control.request_trial(), Err(DeviceError::Busy));
        control.confirm().unwrap();
        assert_eq!(control.state(), Ok(State::Stable));
    }
    #[test]
    fn failed_or_unobserved_writes_are_sticky() {
        for failure in [Some(DeviceError::Io), None] {
            let mut control = owner(State::Stable);
            control.stage_update(&mut &[0; 32][..], 32).unwrap();
            control.backend.failure = failure;
            control.backend.ignore = true;
            let expected = failure.unwrap_or(DeviceError::InvalidState);
            assert_eq!(control.request_trial(), Err(expected));
            assert_eq!(control.state(), Err(expected));
            assert_eq!(control.request_trial(), Err(expected));
            assert_eq!(control.confirm(), Err(expected));
            assert_eq!(control.backend.writes, 2);
        }
    }
    #[test]
    fn staging_admission_failure_and_reader_unwind_are_sticky() {
        let mut control = owner(State::Stable);
        control.stage_update(&mut &[0; 32][..], 32).unwrap();
        assert_eq!(control.state(), Ok(State::Stable));
        assert_eq!(control.backend.writes, 1);
        control.request_trial().unwrap();
        assert_eq!(control.state(), Ok(State::Pending));
        for state in [State::Pending, State::Trial] {
            let mut control = owner(state);
            assert_eq!(
                control.stage_update(&mut &b"image"[..], 5),
                Err(DeviceError::Busy)
            );
            assert_eq!(control.backend.writes, 0);
        }
        let mut control = owner(State::Stable);
        control.backend.failure = Some(DeviceError::Io);
        assert_eq!(
            control.stage_update(&mut &b"image"[..], 5),
            Err(DeviceError::Io)
        );
        assert_eq!(control.request_trial(), Err(DeviceError::Io));
        assert_eq!(control.backend.writes, 1);
        struct Panics;
        impl std::io::Read for Panics {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                panic!("interrupted source")
            }
        }
        let mut control = owner(State::Stable);
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
            || control.stage_update(&mut Panics, 32)
        ))
        .is_err());
        assert_eq!(control.request_trial(), Err(DeviceError::Io));
    }
}
