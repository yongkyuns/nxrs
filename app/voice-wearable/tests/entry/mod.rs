use super::*;

struct Record {
    bytes: Vec<u8>,
    protection: CredentialProtection,
    reads: usize,
}

impl Store for Record {
    fn get(&mut self, _: &str, out: &mut [u8]) -> Result<Option<usize>, settings::Error> {
        self.reads += 1;
        if self.bytes.len() > out.len() {
            return Err(settings::Error::BufferTooSmall);
        }
        out[..self.bytes.len()].copy_from_slice(&self.bytes);
        Ok((!self.bytes.is_empty()).then_some(self.bytes.len()))
    }
    fn set(&mut self, _: &str, _: &[u8]) -> Result<(), settings::Error> {
        panic!("entry must never provision settings")
    }
    fn remove(&mut self, _: &str) -> Result<(), settings::Error> {
        panic!("entry must never erase settings")
    }
}

impl CredentialStore for Record {
    fn protection(&self) -> CredentialProtection {
        self.protection
    }
}

struct Erased;

impl flash::Partition for Erased {
    fn geometry(&self) -> flash::Geometry {
        flash::Geometry {
            capacity: 2048,
            program_size: 32,
            erase_size: 1024,
        }
    }
    fn read(&mut self, _: u32, out: &mut [u8]) -> Result<(), flash::Error> {
        out.fill(0xff);
        Ok(())
    }
    fn program(&mut self, _: u32, _: &[u8]) -> Result<(), flash::Error> {
        panic!("startup must never program recording flash")
    }
    fn erase(&mut self, _: u32, _: u32) -> Result<(), flash::Error> {
        panic!("startup must never erase recording flash")
    }
}

#[test]
fn history_identity_requires_exact_provisioned_record() {
    let mut store = Record {
        bytes: 123u64.to_le_bytes().to_vec(),
        protection: CredentialProtection::OsProtected,
        reads: 0,
    };
    let history = open_history(&mut store, || Ok(Erased)).unwrap();
    assert_eq!(history.range().unwrap().next.history_id, 123);
    for invalid in [vec![], vec![0; 8], vec![1; 7], vec![1; 9]] {
        store.bytes = invalid;
        assert!(open_history::<Erased>(&mut store, || panic!(
            "invalid history identity opened recording flash"
        ))
        .is_err());
    }
}

#[test]
fn assistant_requires_protected_exact_key() {
    let mut store = Record {
        bytes: vec![3; 32],
        protection: CredentialProtection::UnprotectedDevelopment,
        reads: 0,
    };
    let mut key = [1; 32];
    assert_eq!(
        assistant_key(&mut store, &mut key),
        Err(AssistantError::Credentials)
    );
    assert_eq!(key, [0; 32]);
    assert_eq!(store.reads, 0);
    store.protection = CredentialProtection::OsProtected;
    assert_eq!(assistant_key(&mut store, &mut key), Ok(()));
    assert_eq!(key, [3; 32]);
    for invalid in [vec![], vec![0; 32], vec![3; 31], vec![3; 33]] {
        store.bytes = invalid;
        assert!(assistant_key(&mut store, &mut key).is_err());
        assert_eq!(key, [0; 32]);
    }
}
