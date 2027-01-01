//! Single borrowed-key TLS connection. The SDK does not own sockets or clocks.
use super::*;
use crate::Stream;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

const RECORD: usize = crate::RECORD_BYTES;
const CERTIFICATE_LIMIT: usize = 4096;
const HANDSHAKE: Duration = Duration::from_secs(5);
const VERIFY_STEP_OPS: u32 = 64;
// RFC 5280 id-kp-serverAuth/clientAuth OID contents, parsed by the SDK.
const SERVER_AUTH: &[u8] = b"\x2b\x06\x01\x05\x05\x07\x03\x01";
const CLIENT_AUTH: &[u8] = b"\x2b\x06\x01\x05\x05\x07\x03\x02";
thread_local! { static CLOCK: Cell<Option<i64>> = const { Cell::new(None) }; }

/// Native SDK clock ABI. No ambient system UTC or retained owner pointer.
/// # Safety
/// A non-null output is writable signed 64-bit SDK time storage.
#[no_mangle]
pub unsafe extern "C" fn tls_platform_time(output: *mut i64) -> i64 {
    let active = INVOCATION.try_with(|p| !p.get().is_null()).unwrap_or(false);
    let time = if active {
        CLOCK.try_with(Cell::get).ok().flatten()
    } else {
        None
    };
    let value = time.unwrap_or_else(|| {
        UNEXPECTED_CALLBACK.store(true, Ordering::Release);
        -1
    });
    if !output.is_null() {
        unsafe { *output = value };
    }
    value
}

fn timed(identity: &Identity, epoch: i64, action: impl FnOnce() -> c_int) -> Result<c_int, Error> {
    struct Reset(Option<i64>);
    impl Drop for Reset {
        fn drop(&mut self) {
            CLOCK.with(|slot| slot.set(self.0));
        }
    }
    let reset = Reset(CLOCK.with(|slot| slot.replace(Some(epoch))));
    let result = identity.sdk_status(action);
    drop(reset);
    result
}

fn verify(
    identity: &Identity,
    epoch: i64,
    restart: Option<Opaque<'static>>,
    progress: &mut impl FnMut() -> Result<(), Error>,
    mut operation: impl FnMut(*mut c_void) -> c_int,
) -> Result<(), Error> {
    loop {
        progress()?;
        let status = timed(identity, epoch, || {
            let Some(restart) = &restart else {
                return operation(ptr::null_mut());
            };
            // TF-PSA's step limit is global. Restore it before running media
            // or any other SDK operation on this single-threaded owner.
            let previous = unsafe { psa_interruptible_get_max_ops() };
            unsafe { psa_interruptible_set_max_ops(VERIFY_STEP_OPS) };
            let status = operation(restart.pointer());
            unsafe { psa_interruptible_set_max_ops(previous) };
            status
        })?;
        if status == 0 {
            return Ok(());
        }
        if restart.is_none() || status != unsafe { tls_ecc_in_progress() } {
            return Err(Error::Authentication);
        }
    }
}

fn bytes<'a>(owner: &'a Opaque<'_>, view: View) -> Result<&'a [u8], Error> {
    let mut size = 0;
    // SAFETY: each caller pairs a parsed/initialized SDK owner with its getter.
    // The SDK keeps these read-only buffers until the owning context is freed.
    let pointer = unsafe { view(owner.pointer(), &mut size) };
    if pointer.is_null() || size == 0 || size > 16_384 {
        return Err(Error::Authentication);
    }
    Ok(unsafe { std::slice::from_raw_parts(pointer, size) })
}

fn sha256(identity: &Identity, input: &[u8]) -> Result<[u8; 32], Error> {
    let mut fingerprint = [0; 32];
    let mut length = 0;
    // SAFETY: bounded buffers remain live for the synchronous SDK hash.
    identity.sdk(|| unsafe {
        psa_hash_compute(
            tls_sha256_algorithm(),
            input.as_ptr(),
            input.len(),
            fingerprint.as_mut_ptr(),
            fingerprint.len(),
            &mut length,
        )
    })?;
    if length != fingerprint.len() {
        return Err(Error::Crypto);
    }
    Ok(fingerprint)
}

fn uri(owner: &Opaque<'_>, expected: &str) -> Result<(), Error> {
    // SAFETY: the parsed certificate owns this list and all its buffers until
    // owner is retired; no native view escapes this synchronous comparison.
    let mut entry = unsafe { tls_crt_sans(owner.pointer()) };
    let mut matched = false;
    for _ in 0..8 {
        if entry.is_null() {
            break;
        }
        let mut size = 0;
        let pointer = unsafe { tls_sequence_bytes(entry, &mut size) };
        if pointer.is_null() || size == 0 || size > 256 {
            return Err(Error::Authentication);
        }
        if unsafe { tls_sequence_tag(entry) == tls_uri_tag() } {
            let actual = unsafe { std::slice::from_raw_parts(pointer, size) };
            if matched || actual != expected.as_bytes() {
                return Err(Error::Authentication);
            }
            matched = true;
        }
        entry = unsafe { tls_sequence_next(entry) };
    }
    if matched && entry.is_null() {
        Ok(())
    } else {
        Err(Error::Authentication)
    }
}

struct Roots {
    own: Opaque<'static>,
    issuer: Opaque<'static>,
    peer: Opaque<'static>,
    crl: Opaque<'static>,
}
impl Roots {
    fn parse(
        identity: &Identity,
        certs: Certificates<'_>,
        epoch: i64,
        previous: Option<&Self>,
        progress: &mut impl FnMut() -> Result<(), Error>,
    ) -> Result<Self, Error> {
        certs.policy.validate()?;
        if [certs.own, certs.issuer, certs.approved_peer]
            .iter()
            .any(|v| v.is_empty() || v.len() > CERTIFICATE_LIMIT)
            || certs.revocations.is_empty()
            || certs.revocations.len() > 16_384
        {
            return Err(Error::Capacity);
        }
        if sha256(identity, certs.issuer)? != certs.policy.issuer_sha256 {
            return Err(Error::Authentication);
        }
        // SAFETY: exact SDK layouts, paired constructors/destructors, fresh contexts.
        let new_crt = || unsafe {
            Opaque::new(
                tls_crt_size(),
                tls_crt_align(),
                mbedtls_x509_crt_init,
                mbedtls_x509_crt_free,
            )
        };
        let roots = Self {
            own: new_crt()?,
            issuer: new_crt()?,
            peer: new_crt()?,
            crl: unsafe {
                Opaque::new(
                    tls_crl_size(),
                    tls_crl_align(),
                    mbedtls_x509_crl_init,
                    mbedtls_x509_crl_free,
                )?
            },
        };
        for (owner, der) in [
            (&roots.own, certs.own),
            (&roots.issuer, certs.issuer),
            (&roots.peer, certs.approved_peer),
        ] {
            identity.sdk(|| unsafe {
                mbedtls_x509_crt_parse_der(owner.pointer(), der.as_ptr(), der.len())
            })?;
            if bytes(owner, tls_crt_raw)? != der {
                return Err(Error::Authentication);
            }
            if unsafe {
                tls_crt_sig_md(owner.pointer()) != tls_sha256()
                    || tls_crt_sig_pk(owner.pointer()) != tls_ecdsa_signature()
            } {
                return Err(Error::Authentication);
            }
        }
        identity.sdk(|| unsafe {
            mbedtls_x509_crl_parse_der(
                roots.crl.pointer(),
                certs.revocations.as_ptr(),
                certs.revocations.len(),
            )
        })?;
        if bytes(&roots.crl, tls_crl_raw)? != certs.revocations
            || bytes(&roots.issuer, tls_crt_subject)? != bytes(&roots.issuer, tls_crt_issuer)?
            || bytes(&roots.issuer, tls_crt_subject)? != bytes(&roots.crl, tls_crl_issuer)?
            || unsafe {
                tls_crl_sig_md(roots.crl.pointer()) != tls_sha256()
                    || tls_crl_sig_pk(roots.crl.pointer()) != tls_ecdsa_signature()
                    || tls_crt_ca(roots.issuer.pointer()) != 1
                    || tls_crt_usage(roots.issuer.pointer()) != tls_ca_usage()
            }
        {
            return Err(Error::Authentication);
        }
        uri(&roots.own, &certs.policy.own_uri)?;
        uri(&roots.peer, &certs.policy.peer_uri)?;
        if let Some(previous) = previous {
            for (old, new) in [(&previous.own, &roots.own), (&previous.peer, &roots.peer)] {
                if bytes(old, tls_crt_public_key)? != bytes(new, tls_crt_public_key)? {
                    return Err(Error::Authentication);
                }
            }
        }
        // The single issuer and signed CRL apply to both leaves. Check that
        // signature once and check each leaf's serial with the SDK below.
        // `cutoff` checks the validity of all four documents before use.
        let digest = sha256(identity, bytes(&roots.crl, tls_crl_signed_bytes)?)?;
        let signature = bytes(&roots.crl, tls_crl_signature)?;
        let restart = previous
            .map(|_| unsafe {
                Opaque::new(
                    tls_pk_restart_size(),
                    tls_pk_restart_align(),
                    mbedtls_pk_restart_init,
                    mbedtls_pk_restart_free,
                )
            })
            .transpose()?;
        verify(identity, epoch, restart, progress, |restart| unsafe {
            tls_pk_verify_sha256(
                tls_crt_pk(roots.issuer.pointer()),
                digest.as_ptr(),
                digest.len(),
                signature.as_ptr(),
                signature.len(),
                restart,
            )
        })?;
        for (owner, purpose) in [(&roots.own, SERVER_AUTH), (&roots.peer, CLIENT_AUTH)] {
            if bytes(owner, tls_crt_issuer)? != bytes(&roots.issuer, tls_crt_subject)?
                || bytes(owner, tls_crt_eku)? != purpose
                || unsafe {
                    tls_crt_ca(owner.pointer()) != 0
                        || tls_crt_usage(owner.pointer()) != tls_sign_usage()
                        || !tls_crt_eku_next(owner.pointer()).is_null()
                        || mbedtls_x509_crt_is_revoked(owner.pointer(), roots.crl.pointer()) != 0
                }
            {
                return Err(Error::Authentication);
            }
            let restart = previous
                .map(|_| unsafe {
                    Opaque::new(
                        tls_crt_restart_size(),
                        tls_crt_restart_align(),
                        mbedtls_x509_crt_restart_init,
                        mbedtls_x509_crt_restart_free,
                    )
                })
                .transpose()?;
            let mut flags = u32::MAX;
            verify(identity, epoch, restart, progress, |restart| unsafe {
                tls_crt_verify(owner.pointer(), roots.issuer.pointer(), &mut flags, restart)
            })?;
            if flags != 0 {
                return Err(Error::Authentication);
            }
        }
        if previous.is_none() {
            let pk = identity.pk.as_ref().ok_or(Error::Poisoned)?;
            identity.sdk(|| unsafe {
                mbedtls_pk_check_pair(tls_crt_pk(roots.own.pointer()), pk.pointer())
            })?;
        }
        progress()?;
        Ok(roots)
    }
    fn future(&self, identity: &Identity, epoch: i64) -> Result<bool, Error> {
        // SAFETY: pointers remain fields of their SDK owners for this call.
        let status = timed(identity, epoch, || unsafe {
            i32::from(
                [
                    tls_crt_from(self.own.pointer()),
                    tls_crt_from(self.issuer.pointer()),
                    tls_crt_from(self.peer.pointer()),
                    tls_crl_from(self.crl.pointer()),
                ]
                .iter()
                .any(|p| mbedtls_x509_time_is_future(*p) != 0),
            )
        })?;
        Ok(status != 0)
    }
    fn expired(&self, identity: &Identity, epoch: i64) -> Result<bool, Error> {
        // +1 rejects equality at notAfter/nextUpdate too; the native predicate
        // otherwise treats its exact second as still valid.
        let status = timed(identity, epoch + 1, || unsafe {
            i32::from(
                [
                    tls_crt_until(self.own.pointer()),
                    tls_crt_until(self.issuer.pointer()),
                    tls_crt_until(self.peer.pointer()),
                    tls_crl_until(self.crl.pointer()),
                ]
                .iter()
                .any(|p| mbedtls_x509_time_is_past(*p) != 0),
            )
        })?;
        Ok(status != 0)
    }
    fn cutoff(&self, identity: &Identity, time: &TimeLease) -> Result<Instant, Error> {
        let (lower, upper, _) = time.sample()?;
        if self.future(identity, lower)? || self.expired(identity, upper)? {
            return Err(Error::Time);
        }
        // Find an earlier certificate/CRL expiry within the short time lease,
        // using the SDK's parsed dates rather than another calendar parser.
        let mut low = upper;
        let mut high = time.epoch + 62;
        if !self.expired(identity, high)? {
            return Ok(time.expires);
        }
        while high - low > 1 {
            let mid = low + (high - low) / 2;
            if self.expired(identity, mid)? {
                high = mid;
            } else {
                low = mid;
            }
        }
        time.deadline_before(high)
    }
}

/// Parsed, validated enrollment and native server configuration. The config
/// borrows the certificate owners and PSA key, so it is declared first and
/// retires before those owners.
pub(super) struct Enrollment {
    config: Opaque<'static>,
    roots: Roots,
}
impl Enrollment {
    pub(super) fn configure(
        identity: &Identity,
        certificates: Certificates<'_>,
        time: &TimeLease,
        previous: Option<&Self>,
        progress: &mut impl FnMut() -> Result<(), Error>,
    ) -> Result<Self, Error> {
        if let Some(previous) = previous {
            if certificates.issuer != bytes(&previous.roots.issuer, tls_crt_raw)? {
                return Err(Error::Authentication);
            }
            uri(&previous.roots.own, &certificates.policy.own_uri)?;
            uri(&previous.roots.peer, &certificates.policy.peer_uri)?;
        }
        let (_, upper, _) = time.sample()?;
        let roots = Roots::parse(
            identity,
            certificates,
            upper,
            previous.map(|p| &p.roots),
            progress,
        )?;
        // SAFETY: exact SDK layout and matching initialization/free operations.
        let config = unsafe {
            Opaque::new(
                tls_config_size(),
                tls_config_align(),
                mbedtls_ssl_config_init,
                mbedtls_ssl_config_free,
            )?
        };
        identity.sdk(|| unsafe {
            mbedtls_ssl_config_defaults(
                config.pointer(),
                tls_server_endpoint(),
                tls_stream_transport(),
                tls_default_preset(),
            )
        })?;
        unsafe {
            mbedtls_ssl_conf_authmode(config.pointer(), tls_verify_required());
            tls_ssl_min_version(config.pointer(), tls_version12());
            tls_ssl_max_version(config.pointer(), tls_version13());
            mbedtls_ssl_conf_ca_chain(
                config.pointer(),
                roots.issuer.pointer(),
                roots.crl.pointer(),
            );
        }
        let pk = identity.pk.as_ref().ok_or(Error::Poisoned)?;
        identity.sdk(|| unsafe {
            mbedtls_ssl_conf_own_cert(config.pointer(), roots.own.pointer(), pk.pointer())
        })?;
        // Include configuration work in the initial validation. Later accepts
        // and refreshes independently recalculate this deadline from fresh time.
        roots.cutoff(identity, time)?;
        Ok(Self { config, roots })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadProbe {
    Inactive,
    Reading,
    Blocked,
    Sent,
}

struct Socket<T> {
    stream: RefCell<Option<T>>,
    until: Cell<Instant>,
    last: Cell<Instant>,
    calls: Cell<u8>,
    bytes: Cell<usize>,
    fault: Cell<bool>,
    read_probe: Cell<ReadProbe>,
}
impl<T: Stream> Socket<T> {
    fn retire(&mut self) {
        if let Some(stream) = self.stream.get_mut().take() {
            stream.retire();
        }
    }

    fn budget(&self, size: usize) -> Option<usize> {
        let now = Instant::now();
        if now >= self.until.get() || now < self.last.get() {
            self.fault.set(true);
            return None;
        }
        self.last.set(now);
        if size == 0 || size > 2 * RECORD {
            self.fault.set(true);
            return None;
        }
        if self.calls.get() == 0 || self.bytes.get() == 0 {
            return None;
        }
        self.calls.set(self.calls.get() - 1);
        Some(size.min(self.bytes.get()))
    }
}
unsafe extern "C" fn send<T: Stream>(context: *mut c_void, input: *const u8, size: usize) -> c_int {
    // SAFETY: BIO borrows this stable owned storage only while the SSL context lives;
    // SDK-provided input is readable for size bytes. There is no async callback.
    let socket = unsafe { &*context.cast::<Socket<T>>() };
    if socket.read_probe.get() != ReadProbe::Inactive {
        socket.read_probe.set(ReadProbe::Sent);
    }
    let Some(size) = socket.budget(size) else {
        return unsafe { tls_want_write() };
    };
    let Ok(mut stream) = socket.stream.try_borrow_mut() else {
        socket.fault.set(true);
        return unsafe { tls_io_failure() };
    };
    let Some(stream) = stream.as_mut() else {
        socket.fault.set(true);
        return unsafe { tls_io_failure() };
    };
    let result = super::write_profile::socket(|| {
        stream.write(unsafe { std::slice::from_raw_parts(input, size) })
    });
    match result {
        Ok(n) if n > 0 && n <= size => {
            socket.bytes.set(socket.bytes.get() - n);
            n as c_int
        }
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        unsafe { tls_want_write() },
        _ => {
            socket.fault.set(true);
            unsafe { tls_io_failure() }
        }
    }
}
unsafe extern "C" fn recv<T: Stream>(context: *mut c_void, output: *mut u8, size: usize) -> c_int {
    // SAFETY: same BIO lifetime; SDK supplies writable output for size bytes.
    let socket = unsafe { &*context.cast::<Socket<T>>() };
    if socket.read_probe.get() == ReadProbe::Blocked {
        socket.read_probe.set(ReadProbe::Reading);
    }
    let Some(size) = socket.budget(size) else {
        return unsafe { tls_want_read() };
    };
    let Ok(mut stream) = socket.stream.try_borrow_mut() else {
        socket.fault.set(true);
        return unsafe { tls_io_failure() };
    };
    let Some(stream) = stream.as_mut() else {
        socket.fault.set(true);
        return unsafe { tls_io_failure() };
    };
    match stream.read(unsafe { std::slice::from_raw_parts_mut(output, size) }) {
        Ok(n) if n > 0 && n <= size => {
            socket.bytes.set(socket.bytes.get() - n);
            n as c_int
        }
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
            if socket.read_probe.get() == ReadProbe::Reading {
                socket.read_probe.set(ReadProbe::Blocked);
            }
            unsafe { tls_want_read() }
        }
        Err(error) if error.kind() == io::ErrorKind::Interrupted => unsafe { tls_want_read() },
        _ => {
            socket.fault.set(true);
            unsafe { tls_io_failure() }
        }
    }
}

enum Peer<'a> {
    #[cfg(feature = "pairing")]
    Paired { config: Opaque<'a> },

    Enrolled {
        enrollment: Rc<Enrollment>,
        time: TimeLease,
    },
    Pinned {
        config: Opaque<'a>,
        sha256: [u8; 32],
    },
}
impl Peer<'_> {
    fn config(&self) -> &Opaque<'_> {
        match self {
            Self::Enrolled { enrollment, .. } => &enrollment.config,
            Self::Pinned { config, .. } => config,
            #[cfg(feature = "pairing")]
            Self::Paired { config } => config,
        }
    }
    fn sample(&self) -> Result<(i64, i64, Instant), Error> {
        match self {
            Self::Enrolled { time, .. } => time.sample(),
            // Exact-pin bootstrap has a monotonic deadline, not a UTC claim.
            Self::Pinned { .. } => Ok((0, 0, Instant::now())),
            #[cfg(feature = "pairing")]
            Self::Paired { .. } => Ok((0, 0, Instant::now())),
        }
    }
}

// Stable owned storage for the synchronous BIO callback. The identity's
// reserved arena is borrowed for the entire connection lifetime.
struct Owned<'a, T> {
    allocation: record::Allocation<'a>,
    _value: PhantomData<T>,
}
impl<'a, T> Owned<'a, T> {
    fn new(memory: &'a record::Memory, value: T) -> Result<Self, Error> {
        let allocation = memory.allocate(Layout::new::<T>())?;
        // SAFETY: exclusive aligned storage for T, initialized exactly once.
        unsafe { allocation.pointer().cast::<T>().write(value) };
        Ok(Self {
            allocation,
            _value: PhantomData,
        })
    }
}
impl<T> std::ops::Deref for Owned<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { &*self.allocation.pointer().cast::<T>() }
    }
}
impl<T> std::ops::DerefMut for Owned<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { &mut *self.allocation.pointer().cast::<T>() }
    }
}
impl<T> Drop for Owned<'_, T> {
    fn drop(&mut self) {
        // SAFETY: drop the live value before recycling its storage.
        unsafe { self.allocation.pointer().cast::<T>().drop_in_place() };
    }
}

struct Bytes<'a>(record::Allocation<'a>);
impl std::ops::Deref for Bytes<'_> {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.0.pointer(), self.0.len()) }
    }
}
impl std::ops::DerefMut for Bytes<'_> {
    fn deref_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.0.pointer(), self.0.len()) }
    }
}

/// One nonblocking enrolled server or exact-pin bootstrap client connection.
/// Native crypto execution is synchronous; callers must qualify its CPU/source
/// latency before placing it on a camera capture thread. No worker is implied.
pub struct Connection<'a, T: Stream = TcpStream> {
    ssl: Opaque<'a>,
    peer: Peer<'a>,
    socket: Owned<'a, Socket<T>>,
    pending: Bytes<'a>,
    pending_size: usize,
    identity: &'a Identity,
    until: Instant,
    handshake_until: Instant,
    last_epoch: i64,
    ready: bool,
    closed: bool,
    waiting_for_input: bool,
}
impl Identity {
    /// Create an authenticated TLS server connection over an admitted TCP stream.
    pub fn accept<'a>(
        &'a self,
        stream: TcpStream,
        time: TimeLease,
    ) -> Result<Connection<'a>, Error> {
        self.accept_stream(stream, time)
    }

    /// Generate a commissioning key from the guarded SDK DRBG. Convey it
    /// over a physically trusted path. The product owns its custody;
    /// durable use requires an explicitly admitted credential provider.
    #[cfg(feature = "pairing")]
    pub fn pairing_key(&self) -> Result<[u8; 32], Error> {
        let mut key = [0; 32];
        self.sdk(|| unsafe { psa_generate_random(key.as_mut_ptr(), key.len()) })?;
        Ok(key)
    }

    /// Mutually authenticated TLS 1.2 PSK for a physically commissioned peer.
    /// Each connection uses a high-entropy, locally commissioned key and
    /// a fixed TLS deadline. The caller owns key lifetime and replacement.
    #[cfg(feature = "pairing")]
    pub fn accept_pairing<'a, T: Stream>(
        &'a self,
        stream: T,
        key: &[u8; 32],
    ) -> Result<Connection<'a, T>, Error> {
        // The endpoint comes from the pinned SDK's server enum.
        self.pairing(stream, key, unsafe { tls_server_endpoint() })
    }

    #[cfg(feature = "pairing")]
    fn pairing<'a, T: Stream>(
        &'a self,
        stream: T,
        key: &[u8; 32],
        endpoint: c_int,
    ) -> Result<Connection<'a, T>, Error> {
        if key == &[0; 32] {
            return Err(Error::InvalidInput);
        }
        let config = unsafe {
            Opaque::new_in(
                Some(&self.record),
                tls_config_size(),
                tls_config_align(),
                mbedtls_ssl_config_init,
                mbedtls_ssl_config_free,
            )?
        };
        self.sdk(|| unsafe {
            mbedtls_ssl_config_defaults(
                config.pointer(),
                endpoint,
                tls_stream_transport(),
                tls_default_preset(),
            )
        })?;
        self.sdk(|| unsafe { tls_configure_pairing(config.pointer(), key.as_ptr(), key.len()) })?;
        self.connection(
            stream,
            Peer::Paired { config },
            Instant::now() + Duration::from_secs(3600),
        )
    }

    /// Create a certificate-authenticated TLS server connection over the supplied byte stream.
    pub fn accept_stream<'a, T: Stream>(
        &'a self,
        stream: T,
        time: TimeLease,
    ) -> Result<Connection<'a, T>, Error> {
        let enrollment = self
            .enrollment
            .borrow()
            .clone()
            .ok_or(Error::InvalidInput)?;
        let until = enrollment.roots.cutoff(self, &time)?;
        self.connection(stream, Peer::Enrolled { enrollment, time }, until)
    }

    /// Clock-independent TLS1.3 commissioning channel to an independently
    /// provisioned exact DER certificate SHA-256. No CA/date authentication is
    /// claimed. Handshake proof and the pin must pass before application I/O.
    /// The certificate pin remains authoritative even if that certificate expires;
    /// replace it only through an independently authorized commissioning path.
    /// A reusable pinned session has a fixed monotonic lifetime of at most one
    /// hour. The handshake still has its own short deadline. The caller must
    /// bound each application exchange independently of the session lifetime.
    pub fn connect_pinned<'a, T: Stream>(
        &'a self,
        stream: T,
        certificate_sha256: [u8; 32],
        lifetime: Duration,
    ) -> Result<Connection<'a, T>, Error> {
        if lifetime.is_zero()
            || lifetime > Duration::from_secs(60 * 60)
            || certificate_sha256 == [0; 32]
        {
            return Err(Error::InvalidInput);
        }
        let until = Instant::now() + lifetime;
        // SAFETY: actual SDK configuration layout and matching constructor/free.
        let config = unsafe {
            Opaque::new_in(
                Some(&self.record),
                tls_config_size(),
                tls_config_align(),
                mbedtls_ssl_config_init,
                mbedtls_ssl_config_free,
            )?
        };
        self.sdk(|| unsafe {
            mbedtls_ssl_config_defaults(
                config.pointer(),
                tls_client_endpoint(),
                tls_stream_transport(),
                tls_default_preset(),
            )
        })?;
        // This channel authenticates the exact pinned certificate after TLS's
        // CertificateVerify proof. Normal enrolled connections retain all PKI
        // and UTC checks. Resumption, PSK and early data are not compiled in.
        unsafe {
            mbedtls_ssl_conf_authmode(config.pointer(), tls_verify_none());
            tls_ssl_min_version(config.pointer(), tls_version13());
            tls_ssl_max_version(config.pointer(), tls_version13());
        }
        self.connection(
            stream,
            Peer::Pinned {
                config,
                sha256: certificate_sha256,
            },
            until,
        )
    }

    fn connection<'a, T: Stream>(
        &'a self,
        mut stream: T,
        peer: Peer<'a>,
        until: Instant,
    ) -> Result<Connection<'a, T>, Error> {
        let (lower, _, now) = peer.sample()?;
        #[cfg(feature = "pairing")]
        let handshake = if matches!(peer, Peer::Paired { .. }) {
            Duration::from_secs(20)
        } else {
            HANDSHAKE
        };
        #[cfg(not(feature = "pairing"))]
        let handshake = HANDSHAKE;
        stream.prepare().map_err(|_| Error::Io)?;
        let record_limit =
            stream
                .record_write_limit()
                .min(if matches!(peer, Peer::Enrolled { .. }) {
                    RECORD
                } else {
                    1024
                });
        if record_limit == 0 {
            return Err(Error::InvalidInput);
        }
        let pending = Bytes(
            self.record
                .allocate(Layout::array::<u8>(record_limit).map_err(|_| Error::Capacity)?)?,
        );
        let socket = Owned::new(
            &self.record,
            Socket {
                stream: RefCell::new(Some(stream)),
                until: Cell::new(until.min(now + handshake)),
                last: Cell::new(now),
                calls: Cell::new(0),
                bytes: Cell::new(0),
                fault: Cell::new(false),
                read_probe: Cell::new(ReadProbe::Inactive),
            },
        )?;
        let ssl = unsafe {
            Opaque::new_in(
                Some(&self.record),
                tls_ssl_size(),
                tls_ssl_align(),
                mbedtls_ssl_init,
                mbedtls_ssl_free,
            )?
        };
        {
            let _setup = self.record.setup()?;
            self.sdk(|| unsafe { mbedtls_ssl_setup(ssl.pointer(), peer.config().pointer()) })?;
        }
        // SAFETY: the owned storage remains stable until BIO is detached and SSL freed.
        unsafe {
            mbedtls_ssl_set_bio(
                ssl.pointer(),
                (&*socket as *const Socket<T>).cast_mut().cast(),
                Some(send::<T>),
                Some(recv::<T>),
                None,
            );
        }
        Ok(Connection {
            ssl,
            peer,
            socket,
            pending,
            pending_size: 0,
            identity: self,
            until,
            handshake_until: now + handshake,
            last_epoch: lower,
            ready: false,
            closed: false,
            waiting_for_input: false,
        })
    }
}
impl<T: Stream> Connection<'_, T> {
    fn fail(&mut self, error: Error) -> Error {
        self.closed = true;
        self.pending.fill(0);
        self.pending_size = 0;
        self.socket.retire();
        error
    }
    fn epoch(&mut self) -> Result<i64, Error> {
        if self.closed {
            return Err(Error::Poisoned);
        }
        let (lower, upper, now) = self.peer.sample().map_err(|e| self.fail(e))?;
        if lower < self.last_epoch
            || now < self.socket.last.get()
            || now >= self.until
            || (!self.ready && now >= self.handshake_until)
        {
            return Err(self.fail(Error::Time));
        }
        self.last_epoch = lower;
        self.socket.last.set(now);
        if self.identity.failed() {
            return Err(self.fail(Error::Poisoned));
        }
        Ok(upper)
    }
    // Each transport shares the SDK deadline and record-workspace path across
    // handshake, read, write and close.
    #[inline(never)]
    fn operation(&mut self, action: &mut dyn FnMut(*mut c_void) -> c_int) -> Result<c_int, Error> {
        self.waiting_for_input = false;
        let epoch = self.epoch()?;
        self.socket.calls.set(8);
        self.socket.bytes.set(2 * RECORD);
        self.socket.until.set(if self.ready {
            self.until
        } else {
            self.until.min(self.handshake_until)
        });
        let scratch = if self.ready {
            self.identity.record.enter().map(Some)
        } else {
            match self.peer {
                #[cfg(feature = "pairing")]
                Peer::Paired { .. } => self.identity.record.enter_pairing().map(Some),
                _ => Ok(None),
            }
        };
        let record = scratch.map_err(|error| self.fail(error))?;
        let result = timed(self.identity, epoch, || action(self.ssl.pointer()));
        if let Some(record) = record {
            record.finish().map_err(|e| self.fail(e))?;
        }
        let result = result.map_err(|e| self.fail(e))?;
        self.epoch()?;
        if self.socket.fault.get() {
            return Err(self.fail(Error::Io));
        }
        Ok(result)
    }
    /// One SDK handshake step; true only after the selected peer policy passes.
    pub fn poll(&mut self) -> Result<bool, Error> {
        self.epoch()?;
        if self.ready {
            return Ok(true);
        }
        if unsafe { tls_handshake_over(self.ssl.pointer()) } == 0 {
            let status = self.operation(&mut |p| unsafe { mbedtls_ssl_handshake_step(p) })?;
            if status == unsafe { tls_want_read() } || status == unsafe { tls_want_write() } {
                return Ok(false);
            }
            if status != 0 {
                return Err(self.fail(super::sdk_error(status, Error::Authentication)));
            }
        }
        if unsafe { tls_handshake_over(self.ssl.pointer()) } == 0 {
            return Ok(false);
        }
        let pin = self.authenticated().map_err(|error| self.fail(error))?;
        if !pin {
            return Err(self.fail(Error::Authentication));
        }
        self.ready = true;
        Ok(true)
    }
    fn authenticated(&self) -> Result<bool, Error> {
        Ok(match &self.peer {
            #[cfg(feature = "pairing")]
            Peer::Paired { .. } => unsafe { tls_pairing_cipher(self.ssl.pointer()) },
            Peer::Enrolled { enrollment, .. } => {
                (unsafe { mbedtls_ssl_get_verify_result(self.ssl.pointer()) }) == 0
                    && matches!((bytes(&self.ssl, tls_peer_raw), bytes(&enrollment.roots.peer, tls_crt_raw)),
                                (Ok(actual), Ok(approved)) if actual == approved)
            }
            Peer::Pinned { sha256, .. } => {
                let actual = bytes(&self.ssl, tls_peer_raw)?;
                let mut digest = [0; 32];
                let mut length = 0;
                self.identity.sdk(|| unsafe {
                    psa_hash_compute(
                        tls_sha256_algorithm(),
                        actual.as_ptr(),
                        actual.len(),
                        digest.as_mut_ptr(),
                        digest.len(),
                        &mut length,
                    )
                })?;
                length == digest.len() && digest == *sha256
            }
        })
    }
    /// Refresh before expiry; a closed connection cannot be revived.
    pub fn refresh_time(&mut self, mut time: TimeLease) -> Result<(), Error> {
        self.epoch()?;
        time.raise_lower(self.last_epoch)
            .map_err(|e| self.fail(e))?;
        let (lower, _, _) = time.sample()?;
        let Peer::Enrolled { time: current, .. } = &mut self.peer else {
            return Err(Error::InvalidInput);
        };
        let cutoff = self
            .identity
            .enrollment
            .borrow()
            .as_ref()
            .ok_or(Error::InvalidInput)
            .and_then(|enrollment| enrollment.roots.cutoff(self.identity, &time));
        self.until = match cutoff {
            Ok(until) => until,
            Err(error) => return Err(self.fail(error)),
        };
        *current = time;
        self.last_epoch = lower;
        Ok(())
    }
    /// Bounded close-notify attempt. Drop aborts instead of waiting for a peer.
    pub fn close(&mut self) -> Result<bool, Error> {
        if self.pending_size != 0 {
            return Err(self.fail(Error::InvalidInput));
        }
        let status = self.operation(&mut |p| unsafe { mbedtls_ssl_close_notify(p) })?;
        if status == unsafe { tls_want_read() } || status == unsafe { tls_want_write() } {
            return Ok(false);
        }
        self.closed = true;
        self.socket.retire();
        if status == 0 {
            Ok(true)
        } else {
            Err(Error::Io)
        }
    }
    fn io_status(&mut self, status: c_int) -> io::Result<usize> {
        if status > 0 {
            return Ok(status as usize);
        }
        if status == unsafe { tls_want_read() } || status == unsafe { tls_want_write() } {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        if status == unsafe { tls_peer_closed() } {
            self.closed = true;
            return Ok(0);
        }
        self.fail(Error::Io);
        Err(io::ErrorKind::InvalidData.into())
    }
}
impl<T: Stream> Connection<'_, T> {
    /// Observe whether a bounded TLS read actually has to wait for ingress.
    /// A handshake, a write from the SDK or an exhausted SDK allowance can
    /// require another turn without a corresponding input notification.
    pub fn read_step(&mut self, output: &mut [u8]) -> io::Result<crate::ReadStep> {
        self.read_with_probe(output, true)
    }

    /// Deadline for a stalled `read_when_input` while ingress remains empty.
    /// Service transport readiness and faults earlier. Another TLS operation
    /// or newly queued input invalidates the observation.
    pub fn read_wait_until(&self) -> Option<Instant> {
        (self.waiting_for_input
            && self
                .socket
                .stream
                .try_borrow()
                .is_ok_and(|stream| stream.as_ref().is_some_and(Stream::input_is_empty)))
        .then_some(self.until)
    }

    /// Skip the SDK read when its last operation stalled on input and a live
    /// transport confirms that its receive queue is still empty.
    /// Callers continue to wake on transport readiness, errors and deadlines.
    pub fn read_when_input(&mut self, output: &mut [u8]) -> io::Result<usize> {
        use crate::ReadStep;
        if !output.is_empty() && self.read_wait_until().is_some() {
            let size = output.len().min(RECORD);
            output[..size].fill(0);
            self.epoch()?;
            return Err(io::ErrorKind::WouldBlock.into());
        }
        match self.read_step(output)? {
            ReadStep::Bytes(count) => Ok(count),
            ReadStep::AwaitInput { .. } => {
                self.waiting_for_input = true;
                Err(io::ErrorKind::WouldBlock.into())
            }
            ReadStep::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }

    fn read_with_probe(&mut self, output: &mut [u8], observe: bool) -> io::Result<crate::ReadStep> {
        use crate::ReadStep;
        if output.is_empty() {
            return Ok(ReadStep::Bytes(0));
        }
        let size = output.len().min(RECORD);
        output[..size].fill(0);
        if !self.poll()? {
            return Ok(ReadStep::Pending);
        }
        if observe {
            self.socket.read_probe.set(ReadProbe::Reading);
        }
        let status =
            self.operation(&mut |p| unsafe { mbedtls_ssl_read(p, output.as_mut_ptr(), size) });
        let probe = self.socket.read_probe.replace(ReadProbe::Inactive);
        let result = status.map_err(io::Error::from).and_then(|status| {
            if status == unsafe { tls_want_read() } && probe == ReadProbe::Blocked {
                return Ok(ReadStep::AwaitInput { until: self.until });
            }
            match self.io_status(status) {
                Ok(count) => Ok(ReadStep::Bytes(count)),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(ReadStep::Pending),
                Err(error) => Err(error),
            }
        });
        if !matches!(result, Ok(ReadStep::Bytes(_))) {
            output[..size].fill(0);
        }
        result
    }
}
impl<T: Stream> Read for Connection<'_, T> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        self.read_when_input(output)
    }
}
impl<T: Stream> Write for Connection<'_, T> {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        if input.is_empty() {
            return Ok(0);
        }
        if !self.poll()? {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        if self.pending_size == 0 {
            self.pending_size = input.len().min(self.pending.len());
            self.pending[..self.pending_size].copy_from_slice(&input[..self.pending_size]);
        } else if input.get(..self.pending_size) != Some(&self.pending[..self.pending_size]) {
            self.fail(Error::InvalidInput);
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let pointer = self.pending.as_ptr();
        let size = self.pending_size;
        let result = super::write_profile::sdk(|| {
            let status = self.operation(&mut |p| unsafe { mbedtls_ssl_write(p, pointer, size) })?;
            self.io_status(status)
        });
        if let Ok(n) = result {
            if n > size {
                self.fail(Error::Crypto);
                return Err(io::ErrorKind::InvalidData.into());
            }
            self.pending[..size].fill(0);
            self.pending_size = 0;
        }
        result
    }
    fn flush(&mut self) -> io::Result<()> {
        self.epoch()?;
        if self.pending_size == 0 {
            self.socket
                .stream
                .get_mut()
                .as_mut()
                .ok_or(io::ErrorKind::NotConnected)?
                .flush()
        } else {
            Err(io::ErrorKind::WouldBlock.into())
        }
    }
}
impl<T: Stream> Drop for Connection<'_, T> {
    fn drop(&mut self) {
        // SDK execution and BIO callbacks are synchronous. Detach before freeing
        // SSL; fields then retire SSL/config before certificates, socket or key.
        unsafe {
            mbedtls_ssl_set_bio(self.ssl.pointer(), ptr::null_mut(), None, None, None);
        }
        self.socket.retire();
        self.pending.fill(0);
    }
}

#[cfg(all(test, feature = "probe", not(target_os = "nuttx")))]
mod tests {
    use super::*;
    #[test]
    fn actual_native_clock_uses_only_call_scoped_signed64_observation() {
        let _serial = super::super::tests::serial();
        let identity = crate::open().unwrap();
        let epoch = 1_i64 << 34;
        assert_eq!(
            timed(&identity, epoch, || unsafe {
                ffi::tls_test_clock_probe(epoch)
            }),
            Ok(0)
        );
        assert_eq!(unsafe { ffi::tls_test_clock_probe(-1) }, 0);
        assert_eq!(
            identity.request("device", &mut [0; 1024]),
            Err(Error::Poisoned)
        );
        drop(identity);
        assert!(crate::open().is_ok());
    }
}

#[cfg(all(test, feature = "pairing", not(target_os = "nuttx")))]
mod pairing_tests {
    use super::*;
    use std::collections::VecDeque;

    struct End {
        side: usize,
        read_cap: usize,
        reads: usize,
        queues: Rc<RefCell<[VecDeque<u8>; 2]>>,
    }
    impl Read for End {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            self.reads += 1;
            let mut queues = self.queues.borrow_mut();
            let buffer = &mut queues[self.side];
            if self.read_cap == 0 {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let count = output.len().min(buffer.len()).min(self.read_cap);
            if count == 0 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            for (slot, byte) in output.iter_mut().zip(buffer.drain(..count)) {
                *slot = byte;
            }
            Ok(count)
        }
    }
    impl Write for End {
        fn write(&mut self, input: &[u8]) -> io::Result<usize> {
            let mut queues = self.queues.borrow_mut();
            let buffer = &mut queues[1 - self.side];
            let count = input.len().min(20 - buffer.len());
            if count == 0 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            buffer.extend(&input[..count]);
            Ok(count)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Stream for End {
        fn input_is_empty(&self) -> bool {
            self.read_cap != 0 && self.queues.borrow()[self.side].is_empty()
        }

        fn prepare(&mut self) -> io::Result<()> {
            Ok(())
        }
        fn abort(&mut self) {
            self.queues.borrow_mut()[self.side].clear();
        }
    }

    #[test]
    fn actual_sdk_authenticates_pairing_over_twenty_byte_backpressure() {
        use super::super::tests::{budget, serial};
        let _serial = serial();
        let mut identity = crate::open().unwrap();
        assert_eq!(
            budget(0, || identity.reserve_connection_buffers(2)),
            Err(Error::Capacity)
        );
        identity.reserve_reconnect_memory(2, false).unwrap();
        let key = identity.pairing_key().unwrap();
        for matches in [true, false, true] {
            let queues = Rc::new(RefCell::new([
                VecDeque::with_capacity(20),
                VecDeque::with_capacity(20),
            ]));
            let mut server = budget(0, || {
                identity.accept_pairing(
                    End {
                        side: 0,
                        read_cap: 20,
                        reads: 0,
                        queues: queues.clone(),
                    },
                    &key,
                )
            })
            .unwrap();
            let mut client_key = key;
            if !matches {
                client_key[0] ^= 1;
            }
            let mut client = budget(0, || {
                identity.pairing(
                    End {
                        side: 1,
                        read_cap: 20,
                        reads: 0,
                        queues: queues.clone(),
                    },
                    &client_key,
                    unsafe { tls_client_endpoint() },
                )
            })
            .unwrap();
            assert!(matches!(
                identity.accept_pairing(
                    End {
                        side: 0,
                        read_cap: 20,
                        reads: 0,
                        queues: Rc::new(RefCell::default())
                    },
                    &key
                ),
                Err(Error::Capacity)
            ));
            let mut rejected = false;
            let mut received = false;
            let mut sent = false;
            let mut checked_idle = false;
            let mut checked_budget = false;
            for _ in 0..8192 {
                match budget(0, || (server.poll(), client.poll())) {
                    (Err(Error::Authentication), _) | (_, Err(Error::Authentication)) => {
                        rejected = true;
                        break;
                    }
                    (Ok(true), Ok(true)) => {
                        if !checked_idle {
                            let mut byte = [0];
                            client.socket.stream.get_mut().as_mut().unwrap().read_cap = 0;
                            assert_eq!(
                                client.read_step(&mut byte).unwrap(),
                                crate::ReadStep::Pending
                            );
                            assert_eq!(client.read_wait_until(), None);
                            client.socket.stream.get_mut().as_mut().unwrap().read_cap = 20;
                            assert!(matches!(
                                client.read_step(&mut byte).unwrap(),
                                crate::ReadStep::AwaitInput { .. }
                            ));
                            let stalled = io::ErrorKind::WouldBlock;
                            assert_eq!(
                                client.read_when_input(&mut byte).unwrap_err().kind(),
                                stalled
                            );
                            assert_eq!(client.read_wait_until(), Some(client.until));
                            let reads = client.socket.stream.get_mut().as_ref().unwrap().reads;
                            let mut untouched = [0xff];
                            assert_eq!(
                                client.read_when_input(&mut untouched).unwrap_err().kind(),
                                stalled
                            );
                            assert_eq!(untouched, [0]);
                            assert_eq!(
                                client.socket.stream.get_mut().as_ref().unwrap().reads,
                                reads
                            );
                            client.socket.stream.get_mut().as_mut().unwrap().read_cap = 0;
                            assert_eq!(
                                client.read_when_input(&mut byte).unwrap_err().kind(),
                                stalled
                            );
                            assert_eq!(
                                client.socket.stream.get_mut().as_ref().unwrap().reads,
                                reads + 1
                            );
                            client.socket.stream.get_mut().as_mut().unwrap().read_cap = 20;
                            assert_eq!(
                                client.read_when_input(&mut byte).unwrap_err().kind(),
                                stalled
                            );
                            assert_eq!(
                                server.read_when_input(&mut byte).unwrap_err().kind(),
                                stalled
                            );
                            client.socket.stream.get_mut().as_mut().unwrap().read_cap = 20;
                            assert_eq!(
                                client.read_when_input(&mut byte).unwrap_err().kind(),
                                stalled
                            );
                            checked_idle = true;
                        }
                        if !sent {
                            match server.write(b"telemetry") {
                                Ok(9) => {
                                    sent = true;
                                    let reads =
                                        server.socket.stream.get_mut().as_ref().unwrap().reads;
                                    let mut byte = [0];
                                    assert_eq!(
                                        server.read_when_input(&mut byte).unwrap_err().kind(),
                                        io::ErrorKind::WouldBlock
                                    );
                                    assert!(
                                        server.socket.stream.get_mut().as_ref().unwrap().reads
                                            > reads
                                    );
                                }
                                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                                status => panic!("unexpected write: {status:?}"),
                            }
                        }
                        let mut bytes = [0; 9];
                        if !checked_budget && queues.borrow()[1].len() > 8 {
                            assert_eq!(client.read_wait_until(), None);
                            let input = client.socket.stream.get_mut().as_mut().unwrap();
                            input.read_cap = 1;
                            let reads = input.reads;
                            assert_eq!(
                                client.read_when_input(&mut bytes).unwrap_err().kind(),
                                io::ErrorKind::WouldBlock
                            );
                            let input = client.socket.stream.get_mut().as_mut().unwrap();
                            assert_eq!(input.reads - reads, 8);
                            input.read_cap = 20;
                            assert!(!client.waiting_for_input);
                            assert_eq!(client.read_wait_until(), None);
                            checked_budget = true;
                        }
                        match client.read_when_input(&mut bytes) {
                            Ok(9) => {
                                assert_eq!(&bytes, b"telemetry");
                                received = true;
                                break;
                            }
                            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                            status => panic!("unexpected read: {status:?}"),
                        }
                    }
                    (Ok(_), Ok(_)) => {}
                    (server, client) => panic!("unexpected handshake: {server:?}, {client:?}"),
                }
            }
            assert_eq!((received, rejected), (matches, !matches));
            assert_eq!((checked_idle, checked_budget), (matches, matches));
        }
    }
}
