//! The native provider uses an isolated synthetic keychain. It never changes
//! the user's default keychain or reads existing items.
use super::*;
use core::{
    ffi::{c_char, c_void},
    ptr,
};
use std::{ffi::CString, format, os::unix::fs::DirBuilderExt};

type Cf = *const c_void;
const TEST_PASSWORD: &[u8] = b"nxrs-isolated-qualification-only";

unsafe extern "C" {
    fn SecKeychainCreate(
        path: *const c_char,
        length: u32,
        password: Cf,
        prompt: u8,
        access: Cf,
        out: *mut Cf,
    ) -> i32;
    fn SecKeychainLock(keychain: Cf) -> i32;
    fn SecKeychainUnlock(keychain: Cf, length: u32, password: Cf, use_password: u8) -> i32;
    fn SecKeychainDelete(keychain: Cf) -> i32;
    fn SecKeychainCopySearchList(out: *mut Cf) -> i32;
    fn SecKeychainCopyDefault(out: *mut Cf) -> i32;
    fn SecKeychainSetUserInteractionAllowed(allowed: u8) -> i32;
    fn SecKeychainGetUserInteractionAllowed(allowed: *mut u8) -> i32;
    fn CFEqual(first: Cf, second: Cf) -> u8;
    fn CFRelease(value: Cf);
}

struct Selection(Cf, Cf);
impl Selection {
    fn get() -> Self {
        let mut list = ptr::null();
        let mut default = ptr::null();
        // SAFETY: the native APIs return owned refs in live output pointers.
        unsafe {
            assert_eq!(SecKeychainCopySearchList(&mut list), 0);
            // A headless runner may have no default keychain.
            let status = SecKeychainCopyDefault(&mut default);
            assert!(status == 0 || status == -25307 || status == -25291);
        }
        Self(list, default)
    }
    fn same(&self, other: &Self) -> bool {
        let equal = |a: Cf, b: Cf| {
            a == b || (!a.is_null() && !b.is_null() && unsafe { CFEqual(a, b) != 0 })
        };
        equal(self.0, other.0) && equal(self.1, other.1)
    }
}
impl Drop for Selection {
    fn drop(&mut self) {
        // SAFETY: both refs, when present, belong to this snapshot.
        unsafe {
            if !self.0.is_null() {
                CFRelease(self.0);
            }
            if !self.1.is_null() {
                CFRelease(self.1);
            }
        }
    }
}

struct TestStore {
    store: KeychainStore,
    directory: std::path::PathBuf,
    interaction: u8,
}

impl TestStore {
    fn create() -> Self {
        let directory = std::env::temp_dir().join(format!("nxrs-keychain-{}", std::process::id()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&directory)
            .unwrap();
        let path = CString::new(
            directory
                .join("fixture.keychain-db")
                .as_os_str()
                .as_encoded_bytes(),
        )
        .unwrap();
        let mut keychain = ptr::null();
        let mut interaction = 0;
        // SAFETY: the fixture is a private process and creates only a new
        // temporary keychain. Password input and output refs remain live.
        unsafe {
            assert_eq!(SecKeychainGetUserInteractionAllowed(&mut interaction), 0);
            assert_eq!(SecKeychainSetUserInteractionAllowed(0), 0);
            let result = SecKeychainCreate(
                path.as_ptr(),
                TEST_PASSWORD.len() as u32,
                TEST_PASSWORD.as_ptr().cast(),
                0,
                ptr::null(),
                &mut keychain,
            );
            if result != 0 {
                let _ = SecKeychainSetUserInteractionAllowed(interaction);
                let _ = std::fs::remove_dir_all(&directory);
                panic!("temporary keychain creation failed: {result}");
            }
            Self {
                store: KeychainStore(ffi::Keychain::from_test_keychain(keychain).unwrap()),
                directory,
                interaction,
            }
        }
    }
}

impl Drop for TestStore {
    fn drop(&mut self) {
        // SAFETY: the fixture owns this specific newly created keychain.
        unsafe {
            let _ = SecKeychainDelete(self.store.0.test_keychain());
            let _ = SecKeychainSetUserInteractionAllowed(self.interaction);
        }
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

#[test]
fn protected_record_roundtrip_rotation_lock_and_delete_in_isolated_keychain() {
    let before = Selection::get();
    {
        let mut test = TestStore::create();
        let store = &mut test.store;
        assert_eq!(store.protection(), CredentialProtection::OsProtected);
        assert!(!store.requires_radio_quiescence());
        let mut output = [0u8; 32];
        assert_eq!(store.get("credential.fixture", &mut output), Ok(None));
        assert_eq!(store.set("", b"synthetic"), Err(Error::InvalidInput));
        assert_eq!(
            store.set("credential.fixture", b""),
            Err(Error::InvalidInput)
        );
        let first = [1, 0, 3, 255];
        let second = [4, 5, 0, 7, 8];
        store
            .replace_checked("credential.fixture", &first, &mut output)
            .unwrap();
        assert_eq!(
            store.get("credential.fixture", &mut output[..3]),
            Err(Error::BufferTooSmall)
        );
        assert_eq!(
            store.get("credential.fixture", &mut output),
            Ok(Some(first.len()))
        );
        assert_eq!(&output[..first.len()], &first);
        store
            .replace_checked("credential.fixture", &second, &mut output)
            .unwrap();
        assert_eq!(
            store.get("credential.fixture", &mut output),
            Ok(Some(second.len()))
        );
        assert_eq!(&output[..second.len()], &second);

        // SAFETY: lock and unlock apply only to the isolated fixture keychain.
        unsafe {
            let kc = store.0.test_keychain();
            assert_eq!(SecKeychainLock(kc), 0);
            assert_eq!(
                store.get("credential.fixture", &mut output),
                Err(Error::AccessDenied)
            );
            assert_eq!(
                SecKeychainUnlock(
                    kc,
                    TEST_PASSWORD.len() as u32,
                    TEST_PASSWORD.as_ptr().cast(),
                    1
                ),
                0
            );
        }
        assert_eq!(
            store.get("credential.fixture", &mut output),
            Ok(Some(second.len()))
        );
        assert_eq!(&output[..second.len()], &second);
        store.remove("credential.fixture").unwrap();
        store.remove("credential.fixture").unwrap();
        assert_eq!(store.get("credential.fixture", &mut output), Ok(None));
    }
    assert!(
        before.same(&Selection::get()),
        "user keychain selection changed"
    );
}
