//! Shared PSA/X.509 SDK adapter; native calls and callbacks are synchronous.
#![deny(unsafe_op_in_unsafe_fn)]
use crate::Error;
use std::alloc::{Layout, alloc};
use std::cell::{Cell, RefCell};
use std::ffi::{c_int, c_void};
use std::marker::PhantomData;
use std::ptr::{self, NonNull};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{boxed::Box, thread_local};

mod ffi;
use ffi::*;

mod connection;
mod record;
mod tcp;
use crate::{Certificates, TimeLease};
pub use connection::Connection;
pub(crate) use tcp::{tcp_begin, tcp_ready};

fn sdk_error(status: c_int, fallback: Error) -> Error {
    if status == unsafe { tls_memory_error() } {
        Error::Capacity
    } else {
        fallback
    }
}

/// A successful fill must supply the full buffer with cryptographic entropy.
/// Hardware providers must own the documented entropy source, bound acquisition
/// and fill, and return an error on unavailable/unqualified/partial output.
/// Implementations must not call back into this SDK or panic.
pub(crate) trait Entropy {
    fn fill(&mut self, output: &mut [u8]) -> Result<(), EntropyUnavailable>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EntropyUnavailable;

// Private, fallible ownership helpers. Drop rejected values before returning so
// an owned transport/source retires before the caller releases its SDK lease.
fn try_boxed<T>(value: T) -> Result<Box<T>, Error> {
    let layout = Layout::new::<T>();
    let pointer = if layout.size() == 0 {
        NonNull::<T>::dangling()
    } else {
        // SAFETY: nonzero exact T layout; null leaves value owned by this frame.
        NonNull::new(unsafe { alloc(layout) }.cast::<T>()).ok_or(Error::Capacity)?
    };
    // SAFETY: aligned exclusive storage for T (or aligned zero-size storage).
    // Move value exactly once; Box now owns its destructor and matching layout.
    unsafe {
        pointer.as_ptr().write(value);
        Ok(Box::from_raw(pointer.as_ptr()))
    }
}

struct Opaque<'a> {
    storage: record::Allocation<'a>,
    retire: unsafe extern "C" fn(*mut c_void),
}
impl Opaque<'static> {
    unsafe fn new(
        size: usize,
        align: usize,
        initialize: unsafe extern "C" fn(*mut c_void),
        retire: unsafe extern "C" fn(*mut c_void),
    ) -> Result<Self, Error> {
        unsafe { Opaque::new_in(None, size, align, initialize, retire) }
    }
}
impl<'a> Opaque<'a> {
    unsafe fn new_in(
        memory: Option<&'a record::Memory>,
        size: usize,
        align: usize,
        initialize: unsafe extern "C" fn(*mut c_void),
        retire: unsafe extern "C" fn(*mut c_void),
    ) -> Result<Self, Error> {
        if size == 0 || size > 16_384 || align == 0 || align > 64 {
            return Err(Error::Capacity);
        }
        let layout = Layout::from_size_align(size, align).map_err(|_| Error::Capacity)?;
        let storage = match memory {
            Some(memory) => memory.allocate(layout)?,
            None => record::Allocation::new(layout, None)?,
        };
        // SAFETY: caller pairs actual SDK size/alignment and init/free operations.
        unsafe { initialize(storage.pointer().cast()) };
        Ok(Self { storage, retire })
    }
    fn pointer(&self) -> *mut c_void {
        self.storage.pointer().cast()
    }
}
impl Drop for Opaque<'_> {
    fn drop(&mut self) {
        // SAFETY: retire the SDK object before its backing storage is released.
        unsafe { (self.retire)(self.pointer()) };
    }
}

struct Callback<'a> {
    source: RefCell<Box<dyn Entropy + 'a>>,
    failed: AtomicBool,
}
// The SDK driver callback has no userdata parameter. A call-scoped thread-local
// pointer borrows the unmoved owner only during a synchronous SDK operation.
// It is cleared before the operation returns. Foreign/late callbacks cannot
// dereference owner storage. One lease exclusively owns the library's PSA state.
static OWNED: AtomicBool = AtomicBool::new(false);
static UNEXPECTED_CALLBACK: AtomicBool = AtomicBool::new(false);
thread_local! { static INVOCATION: Cell<*mut c_void> = const { Cell::new(ptr::null_mut()) }; }
struct Lease;
impl Drop for Lease {
    fn drop(&mut self) {
        OWNED.store(false, Ordering::Release);
    }
}
struct Invocation;
impl Drop for Invocation {
    fn drop(&mut self) {
        INVOCATION.with(|slot| slot.set(ptr::null_mut()));
    }
}

/// Actual TF-PSA-Crypto driver callback; not a Rust-to-Rust service interface.
///
/// # Safety
/// The SDK supplies writable, disjoint output/estimate buffers for this call.
#[no_mangle]
pub unsafe extern "C" fn mbedtls_platform_get_entropy(
    flags: u32,
    estimate_bits: *mut usize,
    output: *mut u8,
    output_size: usize,
) -> c_int {
    // SAFETY: a native header constant, independent of initialized PSA state.
    let failure = unsafe { tls_entropy_error() };
    if !estimate_bits.is_null() {
        unsafe { *estimate_bits = 0 };
    }
    if estimate_bits.is_null() || output.is_null() || output_size == 0 || output_size > 256 {
        UNEXPECTED_CALLBACK.store(true, Ordering::Release);
        return failure;
    }
    // SAFETY: the actual SDK callback ABI supplies these bounded writable regions.
    let bytes = unsafe { std::slice::from_raw_parts_mut(output, output_size) };
    bytes.fill(0);
    unsafe { *estimate_bits = 0 };
    let pointer = INVOCATION.with(Cell::get);
    if pointer.is_null() {
        UNEXPECTED_CALLBACK.store(true, Ordering::Release);
        return failure;
    }
    // SAFETY: the active synchronous call borrows the unmoved owner.
    let callback = unsafe { &*pointer.cast::<Callback<'_>>() };
    if flags != 0 || callback.failed.load(Ordering::Acquire) {
        callback.failed.store(true, Ordering::Release);
        return failure;
    }
    let Ok(mut source) = callback.source.try_borrow_mut() else {
        callback.failed.store(true, Ordering::Release);
        return failure;
    };
    if source.fill(bytes).is_err()
        || callback.failed.load(Ordering::Acquire)
        || UNEXPECTED_CALLBACK.load(Ordering::Acquire)
    {
        bytes.fill(0);
        callback.failed.store(true, Ordering::Release);
        return failure;
    }
    // The Entropy contract, not a statistical test, supplies this assertion.
    unsafe { *estimate_bits = output_size * 8 };
    0
}

/// A single volatile, non-exportable P-256 signing key. PSA slot isolation is a
/// software policy, not protection against privileged memory access or reset.
/// There is no Clone/Debug implementation and no private-key export method.
pub struct Identity {
    callback: Callback<'static>,
    key: u32,
    // Retire the cached SSL config/certificates before destroying its borrowed
    // PSA key or releasing the SDK lease.
    enrollment: RefCell<Option<Rc<connection::Enrollment>>>,
    pk: Option<Opaque<'static>>,
    _single_thread: PhantomData<Rc<()>>,
    record: record::Memory,
    // Declared last: source and workspace retire before another SDK owner.
    _lease: Lease,
}
impl Identity {
    /// This provider implements pinned TLS client connections.
    pub const SUPPORTS_PINNED_CLIENT: bool = true;

    /// Whether this provider implements authenticated BLE pairing streams.
    #[cfg(feature = "pairing")]
    pub const SUPPORTS_PAIRING: bool = true;

    /// Reserve SDK input, output and setup contexts for up to four connections.
    /// Call once during owner initialization. TLS returns each slot when it
    /// releases the corresponding SDK object. Other SDK allocations retain
    /// their own budgets.
    pub fn reserve_connection_buffers(&mut self, connections: usize) -> Result<(), Error> {
        self.record.reserve_connections(connections)
    }

    /// Reserve reusable connection objects, SDK record buffers and a bounded
    /// native handshake arena. The pinned-client option admits X.509/ECDHE
    /// workspaces; PSK-only owners reserve the smaller arena. Call before the
    /// first connection. Exhaustion returns Capacity without using the OS heap.
    pub fn reserve_reconnect_memory(
        &mut self,
        connections: usize,
        pinned: bool,
    ) -> Result<(), Error> {
        self.record.reserve_reconnects(connections, pinned)
    }

    pub(crate) fn generate(source: impl Entropy + 'static) -> Result<Self, Error> {
        let source: Box<dyn Entropy> = try_boxed(source)?;
        let callback = Callback {
            source: RefCell::new(source),
            failed: AtomicBool::new(false),
        };
        OWNED
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Error::Busy)?;
        let lease = Lease;
        let record = match record::Memory::prepare() {
            Ok(record) => record,
            Err(error) => {
                drop(callback);
                return Err(error);
            }
        };
        UNEXPECTED_CALLBACK.store(false, Ordering::Release);
        let mut identity = Self {
            callback,
            key: 0,
            enrollment: RefCell::new(None),
            pk: None,
            _single_thread: PhantomData,
            record,
            _lease: lease,
        };
        // SAFETY: sole SDK owner; the stable callback source already exists.
        identity.sdk(|| unsafe { psa_crypto_init() })?;
        // SAFETY: all layout/init/retire operations come from the same SDK build.
        let attributes = unsafe {
            Opaque::new(
                tls_attributes_size(),
                tls_attributes_align(),
                tls_attributes_init,
                psa_reset_key_attributes,
            )?
        };
        // SAFETY: native setters operate on the initialized actual SDK attributes.
        unsafe {
            tls_set_type(attributes.pointer(), tls_p256_type());
            tls_set_bits(attributes.pointer(), 256);
            tls_set_usage(attributes.pointer(), tls_sign_hash_usage());
            tls_set_algorithm(attributes.pointer(), tls_ecdsa_sha256());
            tls_set_lifetime(attributes.pointer(), tls_volatile_lifetime());
        }
        // SAFETY: initialized attributes and exclusive key output. Any created
        // key is adopted immediately, including an SDK error/fault path.
        let mut key = 0;
        let result = identity.sdk(|| unsafe { psa_generate_key(attributes.pointer(), &mut key) });
        identity.key = key;
        result?;
        if identity.key == 0 {
            return Err(Error::Crypto);
        }
        let pk = unsafe {
            Opaque::new(
                tls_pk_size(),
                tls_pk_align(),
                mbedtls_pk_init,
                mbedtls_pk_free,
            )?
        };
        identity.sdk(|| unsafe { mbedtls_pk_wrap_psa(pk.pointer(), identity.key) })?;
        identity.pk = Some(pk);
        Ok(identity)
    }

    fn failed(&self) -> bool {
        self.callback.failed.load(Ordering::Acquire) || UNEXPECTED_CALLBACK.load(Ordering::Acquire)
    }

    /// Validate an approved enrollment and prepare immutable native trust
    /// state. The supplied time lease is checked again on every accept and
    /// refresh; this cache never extends certificate validity.
    pub fn configure(
        &mut self,
        certificates: Certificates<'_>,
        time: &TimeLease,
    ) -> Result<(), Error> {
        // A failed replacement must not leave the previous enrollment usable.
        drop(self.enrollment.get_mut().take());
        let enrollment =
            connection::Enrollment::configure(self, certificates, time, None, &mut || Ok(()))?;
        *self.enrollment.get_mut() = Some(Rc::new(enrollment));
        Ok(())
    }

    /// Renew authorization for the same issuer, names and signing keys.
    /// Active connections retain their native configuration and use the new
    /// authorization at their next time refresh. Failure leaves the previous
    /// grant's deadlines in effect. `progress` runs between synchronous SDK calls.
    pub fn renew(
        &self,
        certificates: Certificates<'_>,
        time: &TimeLease,
        mut progress: impl FnMut() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let old = self
            .enrollment
            .borrow()
            .clone()
            .ok_or(Error::InvalidInput)?;
        let next =
            connection::Enrollment::configure(self, certificates, time, Some(&old), &mut progress)?;
        let mut current = self.enrollment.borrow_mut();
        if !current.as_ref().is_some_and(|live| Rc::ptr_eq(live, &old)) {
            return Err(Error::Authentication);
        }
        *current = Some(Rc::new(next));
        Ok(())
    }

    fn sdk(&self, operation: impl FnOnce() -> c_int) -> Result<(), Error> {
        let status = self.sdk_status(operation)?;
        if status == 0 {
            Ok(())
        } else {
            Err(sdk_error(status, Error::Crypto))
        }
    }

    fn sdk_status(&self, operation: impl FnOnce() -> c_int) -> Result<c_int, Error> {
        if self.failed() {
            return Err(Error::Poisoned);
        }
        INVOCATION.with(|slot| {
            if !slot.get().is_null() {
                return Err(Error::Busy);
            }
            // SAFETY: this shared borrow prevents moving the owner during this call.
            slot.set(
                (&self.callback as *const Callback<'static>)
                    .cast_mut()
                    .cast(),
            );
            Ok(())
        })?;
        let invocation = Invocation;
        let status = operation();
        drop(invocation);
        if self.failed() {
            return Err(Error::Entropy);
        }
        if self.record.take_capacity_fault() {
            return Err(Error::Capacity);
        }
        Ok(status)
    }

    /// Create a public PEM CSR with an advisory CN only. The issuer must assign
    /// the approved identity independently. Output must have 512..=4096 bytes;
    /// SDK failures clear that buffer.
    pub fn request(&self, subject_id: &str, output: &mut [u8]) -> Result<usize, Error> {
        if !(512..=4096).contains(&output.len()) {
            return Err(Error::Capacity);
        }
        output.fill(0);
        if self.failed() {
            return Err(Error::Poisoned);
        }
        if subject_id.is_empty()
            || subject_id.len() > 64
            || !subject_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(Error::InvalidInput);
        }
        // Subject identifiers are validated ASCII, at most 64 bytes. The SDK
        // copies this NUL-terminated subject during the synchronous setter.
        let mut subject = [0u8; 68];
        subject[..3].copy_from_slice(b"CN=");
        subject[3..3 + subject_id.len()].copy_from_slice(subject_id.as_bytes());
        // SAFETY: exact SDK layouts and matching init/free, one stable key owner.
        let csr = unsafe {
            Opaque::new(
                tls_csr_size(),
                tls_csr_align(),
                mbedtls_x509write_csr_init,
                mbedtls_x509write_csr_free,
            )?
        };
        let pk = self.pk.as_ref().ok_or(Error::Poisoned)?;
        unsafe {
            mbedtls_x509write_csr_set_key(csr.pointer(), pk.pointer());
            tls_csr_set_md_alg(csr.pointer(), tls_sha256());
        }
        self.sdk(|| unsafe {
            mbedtls_x509write_csr_set_subject_name(csr.pointer(), subject.as_ptr().cast())
        })?;
        let result = self.sdk(|| unsafe {
            mbedtls_x509write_csr_pem(csr.pointer(), output.as_mut_ptr(), output.len())
        });
        if let Err(error) = result {
            output.fill(0);
            return Err(error);
        }
        let length = match output.iter().position(|b| *b == 0) {
            Some(length) => length,
            None => {
                output.fill(0);
                return Err(Error::Crypto);
            }
        };
        if length == 0 || !output[..length].ends_with(b"-----END CERTIFICATE REQUEST-----\n") {
            output.fill(0);
            return Err(Error::Crypto);
        }
        Ok(length)
    }

    /// Require fresh entropy, for example after a supported suspend/resume.
    /// The platform must first establish the source's resource lease. A failed
    /// refresh permanently closes this owner even if the SDK retains old DRBG
    /// state. VM/image cloning and physical source qualification are not inferred.
    pub fn refresh_entropy(&self) -> Result<(), Error> {
        self.sdk(|| unsafe { psa_random_reseed(ptr::null(), 0) })
    }
}
impl Drop for Identity {
    fn drop(&mut self) {
        // SDK borrowed-key context must retire before destroying its PSA key.
        drop(self.enrollment.get_mut().take());
        drop(self.pk.take());
        // SAFETY: all operations and callback execution are synchronous. The
        // sole owner and source remain alive until native PSA/DRBG teardown ends.
        unsafe {
            if self.key != 0 {
                let _ = psa_destroy_key(self.key);
                self.key = 0;
            }
            mbedtls_psa_crypto_free();
        }
    }
}

#[cfg(all(test, not(target_os = "nuttx")))]
mod tests;

#[cfg(feature = "probe")]
mod write_profile {
    use crate::probe::COUNTERS;
    use std::{io, time::Instant};

    pub(crate) fn sdk(write: impl FnOnce() -> io::Result<usize>) -> io::Result<usize> {
        let start = Instant::now();
        let result = write();
        COUNTERS.with(|c| {
            let mut v = c.get();
            v.sdk_calls += 1;
            v.sdk_us += start.elapsed().as_micros() as u64;
            v.accepted_bytes += result.as_ref().copied().unwrap_or(0) as u64;
            c.set(v);
        });
        result
    }
    pub(crate) fn socket(write: impl FnOnce() -> io::Result<usize>) -> io::Result<usize> {
        let start = Instant::now();
        let result = write();
        COUNTERS.with(|c| {
            let mut v = c.get();
            v.socket_calls += 1;
            v.socket_us += start.elapsed().as_micros() as u64;
            v.socket_bytes += result.as_ref().copied().unwrap_or(0) as u64;
            c.set(v);
        });
        result
    }
}

#[cfg(not(feature = "probe"))]
mod write_profile {
    pub(crate) fn sdk<T>(write: impl FnOnce() -> T) -> T {
        write()
    }
    pub(crate) fn socket<T>(write: impl FnOnce() -> T) -> T {
        write()
    }
}
