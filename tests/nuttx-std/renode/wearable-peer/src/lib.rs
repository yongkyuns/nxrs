//! Explicit fixture inputs to the ordinary wearable product composition.
use settings::{CredentialProtection, CredentialStore, Error, Store};

pub struct FixtureCredentials;

impl Store for FixtureCredentials {
    fn get(&mut self, key: &str, output: &mut [u8]) -> Result<Option<usize>, Error> {
        if !matches!(key, "voice.assistant-key" | "watch.peer-key") {
            return Ok(None);
        }
        output.get_mut(..32).ok_or(Error::BufferTooSmall)?.fill(7);
        Ok(Some(32))
    }

    fn set(&mut self, _: &str, _: &[u8]) -> Result<(), Error> {
        Err(Error::AccessDenied)
    }

    fn remove(&mut self, _: &str) -> Result<(), Error> {
        Err(Error::AccessDenied)
    }
}

impl CredentialStore for FixtureCredentials {
    fn protection(&self) -> CredentialProtection {
        // The test double models the admitted provider's contract. Actual
        // Nordic storage protection is qualified separately.
        CredentialProtection::OsProtected
    }
}

pub fn credentials() -> Result<FixtureCredentials, Error> {
    Ok(FixtureCredentials)
}

#[cfg(all(feature = "probe", target_os = "nuttx"))]
pub fn identity() -> Result<tls::Identity, tls::Error> {
    let file = std::fs::File::open("/dev/fixture-entropy").map_err(|_| tls::Error::Entropy)?;
    tls::probe::identity_with_fixture_entropy(file)
}

#[cfg(all(feature = "probe", not(target_os = "nuttx")))]
pub fn identity() -> Result<tls::Identity, tls::Error> {
    Err(tls::Error::Unsupported)
}
