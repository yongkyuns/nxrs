//! Persistent credential custody using macOS's file-based Keychain.
use crate::{validate_key, CredentialProtection, CredentialStore, Error, Store};

#[allow(unsafe_code)]
mod ffi;

/// Ordinary settings still use their existing owning storage API.
pub fn open() -> Result<impl Store, Error> {
    Err::<KeychainStore, _>(Error::Unsupported)
}

pub fn open_credentials() -> Result<impl CredentialStore, Error> {
    ffi::Keychain::open().map(KeychainStore)
}

struct KeychainStore(ffi::Keychain);

impl CredentialStore for KeychainStore {
    fn protection(&self) -> CredentialProtection {
        CredentialProtection::OsProtected
    }
}

impl Store for KeychainStore {
    fn requires_radio_quiescence(&self) -> bool {
        false
    }
    fn get(&mut self, key: &str, output: &mut [u8]) -> Result<Option<usize>, Error> {
        validate_key(key)?;
        self.0.get(key, output)
    }
    fn set(&mut self, key: &str, value: &[u8]) -> Result<(), Error> {
        validate_key(key)?;
        if value.is_empty() {
            return Err(Error::InvalidInput);
        }
        use ffi::Status;
        match self.0.update(key, value)? {
            Status::Done => Ok(()),
            Status::Missing => match self.0.add(key, value)? {
                Status::Done => Ok(()),
                // Another writer created the item between update and add.
                // Retry the update once, never delete the old value first.
                Status::Duplicate if self.0.update(key, value)? == Status::Done => Ok(()),
                _ => Err(Error::Io),
            },
            Status::Duplicate => Err(Error::Io),
        }
    }
    fn remove(&mut self, key: &str) -> Result<(), Error> {
        validate_key(key)?;
        match self.0.remove(key)? {
            ffi::Status::Done | ffi::Status::Missing => Ok(()),
            ffi::Status::Duplicate => Err(Error::Io),
        }
    }
}

#[cfg(test)]
#[allow(unsafe_code)]
#[path = "../../../tests/macos/mod.rs"]
mod tests;
