//! One versioned Wi-Fi profile. Load/save only with the radio and camera idle.
use connectivity::WifiAuth;
use settings::CredentialStore;
use wifi::{Command, Credentials, Passphrase, Ssid};

const KEY: &str = "camera.wifi";
const MAX_RECORD: usize = 4 + 3 + 32 + 63;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidProfile,
    Store(settings::Error),
}

pub struct Profile {
    ssid: Ssid,
    password: [u8; 63],
    length: usize,
}

impl Profile {
    pub fn new(ssid: &[u8], auth: WifiAuth<'_>) -> Result<Self, Error> {
        let ssid = Ssid::new(ssid).map_err(|_| Error::InvalidProfile)?;
        let password = match auth {
            WifiAuth::Open => &[][..],
            WifiAuth::Wpa2Personal(password) => {
                let text = std::str::from_utf8(password).map_err(|_| Error::InvalidProfile)?;
                Passphrase::new(text).map_err(|_| Error::InvalidProfile)?;
                password
            }
        };
        let mut profile = Self {
            ssid,
            password: [0; 63],
            length: password.len(),
        };
        profile.password[..password.len()].copy_from_slice(password);
        Ok(profile)
    }

    fn credentials(&self) -> (&[u8], WifiAuth<'_>) {
        let auth = if self.length == 0 {
            WifiAuth::Open
        } else {
            WifiAuth::Wpa2Personal(&self.password[..self.length])
        };
        (self.ssid.as_bytes(), auth)
    }

    pub fn open_station(
        &self,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Result<impl connectivity::Session, connectivity::Error> {
        let (ssid, auth) = self.credentials();
        connectivity::open_wifi(ssid, auth, wake)
    }

    pub fn command(&self) -> Result<Command, wifi::Error> {
        let credentials = match self.credentials().1 {
            WifiAuth::Open => Credentials::Open,
            WifiAuth::Wpa2Personal(password) => {
                let text = std::str::from_utf8(password).map_err(|_| wifi::Error::InvalidConfig)?;
                Credentials::Wpa2Personal(Passphrase::new(text)?)
            }
        };
        Ok(Command::Connect {
            ssid: self.ssid,
            credentials,
        })
    }

    pub fn load(store: &mut impl CredentialStore) -> Result<Option<Self>, Error> {
        let mut bytes = [0; MAX_RECORD];
        let result = store
            .get(KEY, &mut bytes)
            .map_err(Error::Store)
            .and_then(|length| {
                length
                    .map(|n| Self::decode(bytes.get(..n).ok_or(Error::InvalidProfile)?))
                    .transpose()
            });
        bytes.fill(0);
        result
    }

    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let (header, mode) = match bytes.get(..4) {
            // Legacy protected records have an unambiguous migration. An old
            // empty password may be missing or intentionally open. Refuse it.
            Some(b"NWP1") => (6, 1),
            Some(b"NWP2") => (7, *bytes.get(6).ok_or(Error::InvalidProfile)?),
            _ => return Err(Error::InvalidProfile),
        };
        if bytes.len() < header
            || bytes.len() != header + usize::from(bytes[4]) + usize::from(bytes[5])
            || bytes[4] > 32
        {
            return Err(Error::InvalidProfile);
        }
        let end = header + usize::from(bytes[4]);
        let password = &bytes[end..];
        let auth = match mode {
            0 if password.is_empty() => WifiAuth::Open,
            1 => WifiAuth::Wpa2Personal(password),
            _ => return Err(Error::InvalidProfile),
        };
        Self::new(&bytes[header..end], auth)
    }

    /// Call after a successful join and joined radio retirement. Readback is
    /// checked; power-loss durability remains a property of the native store.
    pub fn save(&self, store: &mut impl CredentialStore) -> Result<(), Error> {
        let mut bytes = [0; MAX_RECORD];
        bytes[..4].copy_from_slice(b"NWP2");
        bytes[4] = self.ssid.as_bytes().len() as u8;
        bytes[5] = self.length as u8;
        bytes[6] = u8::from(self.length != 0);
        let end = 7 + self.ssid.as_bytes().len();
        bytes[7..end].copy_from_slice(self.ssid.as_bytes());
        bytes[end..end + self.length].copy_from_slice(&self.password[..self.length]);
        let value = &bytes[..end + self.length];
        let mut observed = [0; MAX_RECORD];
        let result = store
            .replace_checked(KEY, value, &mut observed)
            .map_err(Error::Store);
        bytes.fill(0);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use settings::Store;
    #[derive(Default)]
    struct Memory(Option<Vec<u8>>, Option<settings::Error>, usize);
    impl Store for Memory {
        fn get(&mut self, _: &str, out: &mut [u8]) -> Result<Option<usize>, settings::Error> {
            if let Some(error) = self.1 {
                return Err(error);
            }
            self.0
                .as_ref()
                .map(|v| {
                    if v.len() > out.len() {
                        return Err(settings::Error::BufferTooSmall);
                    }
                    out[..v.len()].copy_from_slice(v);
                    Ok(v.len())
                })
                .transpose()
        }
        fn set(&mut self, _: &str, value: &[u8]) -> Result<(), settings::Error> {
            if let Some(error) = self.1 {
                return Err(error);
            }
            self.2 += 1;
            self.0 = Some(value.to_vec());
            Ok(())
        }
        fn remove(&mut self, _: &str) -> Result<(), settings::Error> {
            self.0 = None;
            Ok(())
        }
    }
    impl CredentialStore for Memory {
        fn protection(&self) -> settings::CredentialProtection {
            settings::CredentialProtection::UnprotectedDevelopment
        }
    }
    #[test]
    fn bounded_profiles_roundtrip_without_boot_writes() {
        let mut store = Memory::default();
        assert!(Profile::load(&mut store).unwrap().is_none());
        for (ssid, password) in [
            (&b"\xff\0"[..], &b""[..]),
            (&[b's'; 32][..], &[b'p'; 63][..]),
        ] {
            Profile::new(
                ssid,
                if password.is_empty() {
                    WifiAuth::Open
                } else {
                    WifiAuth::Wpa2Personal(password)
                },
            )
            .unwrap()
            .save(&mut store)
            .unwrap();
            let loaded = Profile::load(&mut store).unwrap().unwrap();
            assert_eq!(loaded.ssid.as_bytes(), ssid);
            assert_eq!(&loaded.password[..loaded.length], password);
        }
        assert_eq!(store.2, 2);
    }
    #[test]
    fn legacy_protected_record_is_read_without_rewriting_and_empty_protected_is_rejected() {
        let mut store = Memory(Some(b"NWP1\x03\x08labpassword".to_vec()), None, 0);
        let profile = Profile::load(&mut store).unwrap().unwrap();
        assert!(matches!(
            profile.credentials().1,
            WifiAuth::Wpa2Personal(b"password")
        ));
        assert_eq!(store.2, 0);
        assert!(Profile::new(b"lab", WifiAuth::Wpa2Personal(b"")).is_err());
        profile.save(&mut store).unwrap();
        assert_eq!(&store.0.unwrap()[..7], b"NWP2\x03\x08\x01");
    }

    #[test]
    fn invalid_and_failed_reads_are_not_unprovisioned() {
        for bytes in [
            b"".to_vec(),
            b"NWP2\x01\x00x".to_vec(),
            b"NWP1\x01\x00x".to_vec(),
            b"NWP2\x01\x00\x01x".to_vec(),
            b"NWP2\x01\x08\x00xpassword".to_vec(),
            b"NWP2\x01\x00\x02x".to_vec(),
            b"NWP1\x00\x00".to_vec(),
            b"NWP1\x01\x01xp".to_vec(),
            b"NWP1\x01\x00xx".to_vec(),
            vec![0; MAX_RECORD + 1],
        ] {
            assert!(Profile::load(&mut Memory(Some(bytes), None, 0)).is_err());
        }
        for error in [
            settings::Error::Io,
            settings::Error::Full,
            settings::Error::Corrupt,
        ] {
            let mut store = Memory(None, Some(error), 0);
            assert!(matches!(Profile::load(&mut store), Err(Error::Store(e)) if e == error));
            assert_eq!(
                Profile::new(b"test", WifiAuth::Wpa2Personal(b"password"))
                    .unwrap()
                    .save(&mut store),
                Err(Error::Store(error))
            );
        }
    }
}
