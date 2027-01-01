use crate::{CredentialProtection, CredentialStore, Error, Store};
use std::{fs::File, os::fd::AsRawFd};

#[allow(unsafe_code)]
mod ffi;

/// Open the configured NuttX settings store for ordinary application records.
pub fn open() -> Result<impl Store, Error> {
    open_nvs()
}

/// Until the protected flash storage path is qualified, only an explicit
/// development profile may admit the existing plaintext record partition.
pub fn open_credentials() -> Result<impl CredentialStore, Error> {
    if option_env!("SETTINGS_CREDENTIAL_CUSTODY") != Some("development-unprotected") {
        return Err(Error::Unsupported);
    }
    open_nvs()
}

fn open_nvs() -> Result<Nvs, Error> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/config")
        .map(Nvs)
        .map_err(|_| Error::Io)
}

struct Nvs(File);

impl CredentialStore for Nvs {
    fn protection(&self) -> CredentialProtection {
        CredentialProtection::UnprotectedDevelopment
    }
}

fn key(value: &str) -> Result<[u8; 32], Error> {
    crate::validate_key(value)?;
    let mut bytes = [0; 32];
    bytes[..value.len()].copy_from_slice(value.as_bytes());
    Ok(bytes)
}

fn result(status: i32) -> Result<(), Error> {
    match status {
        0 => Ok(()),
        // NuttX ENOSPC; the target-header binding supplies this classification.
        -1 => Err(Error::Full),
        -3 => Err(Error::Corrupt),
        -4 => Err(Error::InvalidInput),
        _ => Err(Error::Io),
    }
}

#[allow(unsafe_code)]
impl Store for Nvs {
    fn requires_radio_quiescence(&self) -> bool {
        option_env!("SETTINGS_WRITE_QUIESCENCE") != Some("none")
    }

    fn get(&mut self, name: &str, output: &mut [u8]) -> Result<Option<usize>, Error> {
        let name = key(name)?;
        let mut length = output.len();
        // SAFETY: target-header ioctl translation receives bounded live buffers.
        let status = unsafe {
            ffi::config_get(
                self.0.as_raw_fd(),
                name.as_ptr(),
                output.as_mut_ptr(),
                &mut length,
            )
        };
        if status == 1 {
            return Ok(None);
        }
        result(status)?;
        // NVS can succeed after a partial read, which also skips its data CRC.
        if length > output.len() {
            return Err(Error::BufferTooSmall);
        }
        Ok(Some(length))
    }
    fn set(&mut self, name: &str, value: &[u8]) -> Result<(), Error> {
        let name = key(name)?;
        if value.is_empty() {
            return Err(Error::InvalidInput);
        }
        // SAFETY: the native call does not retain either input buffer.
        result(unsafe {
            ffi::config_set(
                self.0.as_raw_fd(),
                name.as_ptr(),
                value.as_ptr(),
                value.len(),
            )
        })
    }
    fn remove(&mut self, name: &str) -> Result<(), Error> {
        let name = key(name)?;
        // SAFETY: the native call does not retain this terminated name.
        result(unsafe { ffi::config_remove(self.0.as_raw_fd(), name.as_ptr()) })
    }
}

#[cfg(test)]
#[allow(unsafe_code)]
#[path = "../../../tests/nuttx/mod.rs"]
mod tests;
