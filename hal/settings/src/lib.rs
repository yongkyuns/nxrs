//! Persistent records and separately admitted credential custody.
//!
//! Applications define the keys and record formats. On NuttX, the profile
//! binds this API to the named record store at `/dev/config`.
#![no_std]
#![deny(unsafe_code)]

#[cfg(any(platform = "nuttx", test))]
extern crate std;

/// Persistent settings or credential storage failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The requested device or operation is unsupported by the selected profile.
    Unsupported,
    /// The key, input value or operation is invalid.
    InvalidInput,
    /// The output buffer cannot hold the stored value.
    BufferTooSmall,
    /// The store cannot admit the supplied record because its capacity is exhausted.
    Full,
    /// The requested record access is not permitted.
    AccessDenied,
    /// The stored record failed validation.
    Corrupt,
    /// Native device access or cleanup failed.
    Io,
}

/// Keys contain 1–31 ASCII letters, digits, '.', '_' or '-'. Values are
/// nonempty. Persistence does not imply encryption or secure deletion.
pub trait Store {
    /// Whether the board requires a quiet radio before updating persistent settings.
    /// A caller must retire its network session before requesting this transition.
    fn requires_radio_quiescence(&self) -> bool {
        true
    }
    /// Only a missing key returns None. On error, discard the output buffer.
    /// A detected corrupt payload returns Corrupt until explicitly replaced
    /// or removed.
    fn get(&mut self, key: &str, output: &mut [u8]) -> Result<Option<usize>, Error>;
    /// Replace a record. A failed persistent write can leave the previous or
    /// new value committed; re-read after recovery before deciding to retry.
    fn set(&mut self, key: &str, value: &[u8]) -> Result<(), Error>;
    /// Logical deletion; previous values may remain in physical storage.
    fn remove(&mut self, key: &str) -> Result<(), Error>;
}

/// Guarantees of the selected persistent credential provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialProtection {
    /// Explicit development-profile opt-in. Secrets may be readable in raw storage.
    UnprotectedDevelopment,
    /// OS-managed encrypted storage with the platform's access policy.
    /// This does not establish hardware-backed key custody or rollback resistance.
    OsProtected,
}

/// Record operations admitted specifically for credentials. Ordinary settings
/// cannot be used to satisfy a protected credential requirement.
pub trait CredentialStore: Store {
    /// Report the credential protection actually supplied by this store.
    fn protection(&self) -> CredentialProtection;

    /// Replace a record and verify exact readback. The caller reserves the
    /// scratch space and owns the required storage/radio quiescence.
    fn replace_checked(
        &mut self,
        key: &str,
        value: &[u8],
        scratch: &mut [u8],
    ) -> Result<(), Error> {
        validate_key(key)?;
        if value.is_empty() {
            return Err(Error::InvalidInput);
        }
        let output = scratch
            .get_mut(..value.len())
            .ok_or(Error::BufferTooSmall)?;
        let result = self.set(key, value).and_then(|()| self.get(key, output));
        let matches = result == Ok(Some(value.len())) && output == value;
        output.fill(0);
        result?;
        if matches {
            Ok(())
        } else {
            Err(Error::Io)
        }
    }
}

fn validate_key(key: &str) -> Result<(), Error> {
    if key.is_empty()
        || key.len() > 31
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    {
        Err(Error::InvalidInput)
    } else {
        Ok(())
    }
}

mod platform;
pub use platform::{open, open_credentials};

#[cfg(test)]
mod test_support;
