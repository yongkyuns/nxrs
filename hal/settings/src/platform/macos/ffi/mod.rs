//! Private Core Foundation and Security framework ABI.
//!
//! The file-based Keychain supports command-line and daemon callers. Pin the
//! selected keychain for every query so changes to the search list cannot
//! redirect an operation to an item in another keychain.
#![allow(non_upper_case_globals, non_snake_case)]

use crate::Error;
use core::{ffi::c_void, ptr};

type Cf = *const c_void;
type MutableCf = *mut c_void;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    static kCFTypeArrayCallBacks: c_void;
    static kCFBooleanTrue: Cf;
    fn CFDictionaryCreateMutable(allocator: Cf, capacity: isize, keys: Cf, values: Cf)
        -> MutableCf;
    fn CFDictionarySetValue(dictionary: MutableCf, key: Cf, value: Cf);
    fn CFArrayCreate(allocator: Cf, values: *const Cf, count: isize, callbacks: Cf) -> Cf;
    fn CFStringCreateWithBytes(
        allocator: Cf,
        bytes: *const u8,
        count: isize,
        encoding: u32,
        external_representation: u8,
    ) -> Cf;
    fn CFDataCreate(allocator: Cf, bytes: *const u8, count: isize) -> Cf;
    fn CFDataGetLength(data: Cf) -> isize;
    fn CFDataGetBytePtr(data: Cf) -> *const u8;
    fn CFGetTypeID(value: Cf) -> usize;
    fn CFDataGetTypeID() -> usize;
    fn CFRelease(value: Cf);
}

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecClass: Cf;
    static kSecClassGenericPassword: Cf;
    static kSecAttrService: Cf;
    static kSecAttrAccount: Cf;
    static kSecValueData: Cf;
    static kSecReturnData: Cf;
    static kSecUseKeychain: Cf;
    static kSecMatchSearchList: Cf;
    static kSecUseAuthenticationUI: Cf;
    static kSecUseAuthenticationUIFail: Cf;

    fn SecKeychainCopyDefault(keychain: *mut Cf) -> i32;
    fn SecItemCopyMatching(query: Cf, result: *mut Cf) -> i32;
    fn SecItemAdd(attributes: Cf, result: *mut Cf) -> i32;
    fn SecItemUpdate(query: Cf, attributes: Cf) -> i32;
    fn SecItemDelete(query: Cf) -> i32;
}

const UTF8: u32 = 0x08000100;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Status {
    Done,
    Missing,
    Duplicate,
}

fn status(code: i32) -> Result<Status, Error> {
    // SecBase.h's OSStatus values; only item-not-found denotes absence.
    match code {
        0 => Ok(Status::Done),
        -25300 => Ok(Status::Missing),
        -25299 => Ok(Status::Duplicate),
        -50 | -26275 => Err(Error::InvalidInput),
        -25293 | -25308 => Err(Error::AccessDenied),
        -25291 | -25307 => Err(Error::Unsupported),
        _ => Err(Error::Io),
    }
}

struct Object(Cf);
impl Object {
    fn from_owned(value: Cf) -> Result<Self, Error> {
        if value.is_null() {
            Err(Error::Io)
        } else {
            Ok(Self(value))
        }
    }
    fn dictionary() -> Result<Self, Error> {
        // SAFETY: framework callbacks retain the keys and values of the dictionary.
        Self::from_owned(unsafe {
            CFDictionaryCreateMutable(
                ptr::null(),
                0,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            )
        })
    }
    fn text(value: &str) -> Result<Self, Error> {
        let len = isize::try_from(value.len()).map_err(|_| Error::InvalidInput)?;
        // SAFETY: CFStringCreateWithBytes copies the live, valid UTF-8 input.
        Self::from_owned(unsafe {
            CFStringCreateWithBytes(ptr::null(), value.as_ptr(), len, UTF8, 0)
        })
    }
    fn data(value: &[u8]) -> Result<Self, Error> {
        let len = isize::try_from(value.len()).map_err(|_| Error::InvalidInput)?;
        // SAFETY: CFDataCreate copies the live bytes.
        Self::from_owned(unsafe { CFDataCreate(ptr::null(), value.as_ptr(), len) })
    }
    fn insert(&self, key: Cf, value: Cf) {
        // SAFETY: this method is used only with our mutable dictionaries and
        // live CF objects. CFDictionarySetValue retains both objects.
        unsafe { CFDictionarySetValue(self.0.cast_mut(), key, value) }
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: every Object exclusively owns one create/copy reference.
        unsafe { CFRelease(self.0) }
    }
}

pub(super) struct Keychain(Object);

impl Keychain {
    pub(super) fn open() -> Result<Self, Error> {
        let mut keychain = ptr::null();
        // SAFETY: the framework initializes an owned reference on success.
        if status(unsafe { SecKeychainCopyDefault(&mut keychain) })? != Status::Done {
            return Err(Error::Unsupported);
        }
        Object::from_owned(keychain).map(Self)
    }

    fn query(&self, name: &str, add: bool) -> Result<Object, Error> {
        let dictionary = Object::dictionary()?;
        let service = Object::text("org.nxrs.device.credentials")?;
        let account = Object::text(name)?;
        // SAFETY: these framework constants remain valid for the process lifetime.
        unsafe {
            dictionary.insert(kSecClass, kSecClassGenericPassword);
            dictionary.insert(kSecAttrService, service.0);
            dictionary.insert(kSecAttrAccount, account.0);
            dictionary.insert(kSecUseAuthenticationUI, kSecUseAuthenticationUIFail);
            if add {
                dictionary.insert(kSecUseKeychain, self.0 .0);
            } else {
                let keychains = [self.0 .0];
                let list = Object::from_owned(CFArrayCreate(
                    ptr::null(),
                    keychains.as_ptr(),
                    1,
                    &raw const kCFTypeArrayCallBacks,
                ))?;
                dictionary.insert(kSecMatchSearchList, list.0);
            }
        }
        Ok(dictionary)
    }

    pub(super) fn get(&self, name: &str, output: &mut [u8]) -> Result<Option<usize>, Error> {
        let query = self.query(name, false)?;
        // SAFETY: the query is a live dictionary and kCFBooleanTrue is a CF object.
        unsafe { query.insert(kSecReturnData, kCFBooleanTrue) };
        let mut value = ptr::null();
        // SAFETY: the query remains live; the result receives an owned CF object.
        let code = unsafe { SecItemCopyMatching(query.0, &mut value) };
        let value = if value.is_null() {
            None
        } else {
            Some(Object(value))
        };
        match status(code)? {
            Status::Missing => return Ok(None),
            Status::Duplicate => return Err(Error::Io),
            Status::Done => {}
        }
        let value = value.ok_or(Error::Io)?;
        // SAFETY: verify the CF type before accessing its data. The owned value
        // stays live for the complete bounded copy.
        let length = unsafe {
            if CFGetTypeID(value.0) != CFDataGetTypeID() {
                return Err(Error::InvalidInput);
            }
            let length = usize::try_from(CFDataGetLength(value.0)).map_err(|_| Error::Io)?;
            if length == 0 {
                return Err(Error::InvalidInput);
            }
            if length > output.len() {
                return Err(Error::BufferTooSmall);
            }
            let bytes = CFDataGetBytePtr(value.0);
            if bytes.is_null() {
                return Err(Error::Io);
            }
            ptr::copy_nonoverlapping(bytes, output.as_mut_ptr(), length);
            length
        };
        Ok(Some(length))
    }

    pub(super) fn add(&self, name: &str, value: &[u8]) -> Result<Status, Error> {
        let attributes = self.query(name, true)?;
        let data = Object::data(value)?;
        // SAFETY: all CF objects remain live during the synchronous call.
        unsafe {
            attributes.insert(kSecValueData, data.0);
            status(SecItemAdd(attributes.0, ptr::null_mut()))
        }
    }

    pub(super) fn update(&self, name: &str, value: &[u8]) -> Result<Status, Error> {
        let query = self.query(name, false)?;
        let attributes = Object::dictionary()?;
        let data = Object::data(value)?;
        // SAFETY: all CF objects remain live during the synchronous call.
        unsafe {
            attributes.insert(kSecValueData, data.0);
            status(SecItemUpdate(query.0, attributes.0))
        }
    }

    pub(super) fn remove(&self, name: &str) -> Result<Status, Error> {
        let query = self.query(name, false)?;
        // SAFETY: the query is a live dictionary scoped to this keychain.
        status(unsafe { SecItemDelete(query.0) })
    }

    #[cfg(test)]
    pub(super) unsafe fn from_test_keychain(keychain: Cf) -> Result<Self, Error> {
        Object::from_owned(keychain).map(Self)
    }

    #[cfg(test)]
    pub(super) fn test_keychain(&self) -> Cf {
        self.0 .0
    }
}
