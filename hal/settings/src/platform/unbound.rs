use crate::{CredentialProtection, CredentialStore, Error, Store};

enum Unavailable {}

impl Store for Unavailable {
    fn get(&mut self, _: &str, _: &mut [u8]) -> Result<Option<usize>, Error> {
        match *self {}
    }
    fn set(&mut self, _: &str, _: &[u8]) -> Result<(), Error> {
        match *self {}
    }
    fn remove(&mut self, _: &str) -> Result<(), Error> {
        match *self {}
    }
}

impl CredentialStore for Unavailable {
    fn protection(&self) -> CredentialProtection {
        match *self {}
    }
}

pub fn open() -> Result<impl Store, Error> {
    Err::<Unavailable, _>(Error::Unsupported)
}

pub fn open_credentials() -> Result<impl CredentialStore, Error> {
    Err::<Unavailable, _>(Error::Unsupported)
}
