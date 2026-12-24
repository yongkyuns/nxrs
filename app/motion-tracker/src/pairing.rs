//! Product-owned pairing record. Persistent custody is admitted by the
//! selected credential provider. No settings I/O occurs on the BLE worker.
use crate::error::PairingError;
use settings::{CredentialStore, Error as SettingsError};
use std::sync::Arc;

const RECORD: &str = "motion.pairing";
const VERSION: u8 = 1;
const LENGTH: usize = 33;

pub(crate) struct Key([u8; 32]);

impl Key {
    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    fn new(bytes: [u8; 32]) -> Result<Self, SettingsError> {
        if bytes.iter().all(|byte| *byte == 0) {
            return Err(SettingsError::InvalidInput);
        }
        Ok(Self(bytes))
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}

pub(crate) struct Prepared {
    pub key: Arc<Key>,
    pub existing: bool,
}

fn load(store: &mut impl CredentialStore) -> Result<Option<Key>, SettingsError> {
    let mut bytes = [0; LENGTH];
    let result = match store.get(RECORD, &mut bytes) {
        Ok(None) => Ok(None),
        Ok(Some(LENGTH)) if bytes[0] == VERSION => {
            let mut key = [0; 32];
            key.copy_from_slice(&bytes[1..]);
            Key::new(key).map(Some)
        }
        Ok(Some(_)) => Err(SettingsError::InvalidInput),
        Err(error) => Err(error),
    };
    bytes.fill(0);
    result
}

fn prepare_with(
    store: &mut impl CredentialStore,
    generate: impl FnOnce() -> Result<[u8; 32], tls::Error>,
) -> Result<Prepared, PairingError> {
    if let Some(key) = load(store).map_err(PairingError::Store)? {
        return Ok(Prepared {
            key: Arc::new(key),
            existing: true,
        });
    }
    let mut generated = generate().map_err(PairingError::Entropy)?;
    let key = Key::new(generated);
    generated.fill(0);
    let key = key.map_err(PairingError::Store)?;
    let mut record = [0; LENGTH];
    record[0] = VERSION;
    record[1..].copy_from_slice(key.bytes());
    let mut scratch = [0; LENGTH];
    let result = store.replace_checked(RECORD, &record, &mut scratch);
    record.fill(0);
    result.map_err(PairingError::Store)?;
    Ok(Prepared {
        key: Arc::new(key),
        existing: false,
    })
}

/// Run before starting the application's acquisition or communications
/// owners. A profile without an admitted provider keeps volatile pairing.
/// A missing record is created once; boot never rewrites a valid key.
pub(crate) fn prepare() -> Result<Option<Prepared>, PairingError> {
    let mut store = match settings::open_credentials() {
        Ok(store) => store,
        Err(SettingsError::Unsupported) => return Ok(None),
        Err(error) => return Err(PairingError::Store(error)),
    };
    prepare_with(&mut store, || tls::open()?.pairing_key()).map(Some)
}

fn forget_with(store: &mut impl CredentialStore) -> Result<(), SettingsError> {
    store.remove(RECORD)?;
    let mut scratch = [0; LENGTH];
    let result = store.get(RECORD, &mut scratch);
    scratch.fill(0);
    match result? {
        None => Ok(()),
        Some(_) => Err(SettingsError::Io),
    }
}

/// Called as a standalone local command with the tracker stopped. The
/// retained Wi-Fi, camera and interval records are independent.
pub(crate) fn forget() -> Result<(), SettingsError> {
    forget_with(&mut settings::open_credentials()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use settings::{CredentialProtection, Store};

    #[derive(Default)]
    struct Memory {
        value: Option<[u8; LENGTH]>,
        writes: usize,
        deny: bool,
    }

    impl Store for Memory {
        fn get(&mut self, key: &str, output: &mut [u8]) -> Result<Option<usize>, SettingsError> {
            assert_eq!(key, RECORD);
            if self.deny {
                return Err(SettingsError::AccessDenied);
            }
            Ok(self.value.map(|record| {
                output.copy_from_slice(&record);
                LENGTH
            }))
        }

        fn set(&mut self, key: &str, bytes: &[u8]) -> Result<(), SettingsError> {
            assert_eq!(key, RECORD);
            self.writes += 1;
            self.value = Some(bytes.try_into().unwrap());
            Ok(())
        }

        fn remove(&mut self, key: &str) -> Result<(), SettingsError> {
            assert_eq!(key, RECORD);
            self.value = None;
            Ok(())
        }
    }

    impl CredentialStore for Memory {
        fn protection(&self) -> CredentialProtection {
            CredentialProtection::OsProtected
        }
    }

    #[test]
    fn commissioned_key_survives_restart_and_forget_requires_a_new_key() {
        let mut store = Memory::default();
        let first = prepare_with(&mut store, || Ok([1; 32])).unwrap();
        assert!(!first.existing);
        let restored = prepare_with(&mut store, || panic!("unexpected generation")).unwrap();
        assert!(restored.existing);
        assert_eq!(first.key.bytes(), restored.key.bytes());
        assert_eq!(store.writes, 1);
        forget_with(&mut store).unwrap();
        let replacement = prepare_with(&mut store, || Ok([2; 32])).unwrap();
        assert_eq!(replacement.key.bytes(), &[2; 32]);
        assert_eq!(store.writes, 2);
    }

    #[test]
    fn failed_or_invalid_read_does_not_replace_or_expose_a_key() {
        let mut store = Memory {
            deny: true,
            ..Memory::default()
        };
        assert!(matches!(
            prepare_with(&mut store, || panic!("unexpected generation")),
            Err(PairingError::Store(SettingsError::AccessDenied))
        ));
        store.deny = false;
        store.value = Some([0; LENGTH]);
        assert!(matches!(
            prepare_with(&mut store, || panic!("unexpected generation")),
            Err(PairingError::Store(SettingsError::InvalidInput))
        ));
        assert_eq!(store.writes, 0);
    }
}
