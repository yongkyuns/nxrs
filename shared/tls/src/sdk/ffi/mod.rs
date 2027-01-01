//! Private SDK ABI declarations; layouts and enums are translated beside this module.
use std::ffi::{c_char, c_int, c_void};

unsafe extern "C" {
    pub(super) fn tls_tcp_socket() -> c_int;
    pub(super) fn tls_tcp_bind_interface(fd: c_int, index: u32) -> c_int;
    pub(super) fn tls_tcp_connect(fd: c_int, address: u32, port: u16) -> c_int;
    pub(super) fn tls_tcp_writable(fd: c_int) -> c_int;
    pub(super) fn tls_attributes_size() -> usize;
    pub(super) fn tls_attributes_align() -> usize;
    pub(super) fn tls_attributes_init(p: *mut c_void);
    pub(super) fn tls_set_type(p: *mut c_void, value: u16);
    pub(super) fn tls_set_bits(p: *mut c_void, value: usize);
    pub(super) fn tls_set_usage(p: *mut c_void, value: u32);
    pub(super) fn tls_set_algorithm(p: *mut c_void, value: u32);
    pub(super) fn tls_set_lifetime(p: *mut c_void, value: u32);
    pub(super) fn tls_p256_type() -> u16;
    pub(super) fn tls_sign_hash_usage() -> u32;
    pub(super) fn tls_ecdsa_sha256() -> u32;
    pub(super) fn tls_volatile_lifetime() -> u32;
    pub(super) fn tls_sha256() -> c_int;
    pub(super) fn tls_sha256_algorithm() -> u32;
    pub(super) fn psa_hash_compute(
        algorithm: u32,
        input: *const u8,
        size: usize,
        output: *mut u8,
        capacity: usize,
        length: *mut usize,
    ) -> c_int;
    pub(super) fn tls_entropy_error() -> c_int;
    pub(super) fn tls_memory_error() -> c_int;
    pub(super) fn tls_record_buffer_size() -> usize;
    pub(super) fn tls_handshake_size() -> usize;
    pub(super) fn tls_ssl_session_size() -> usize;
    pub(super) fn tls_ssl_transform_size() -> usize;
    pub(super) fn tls_pk_size() -> usize;
    pub(super) fn tls_pk_align() -> usize;
    pub(super) fn tls_csr_size() -> usize;
    pub(super) fn tls_csr_align() -> usize;
    pub(super) fn mbedtls_memory_buffer_alloc_init(buffer: *mut u8, len: usize);
    pub(super) fn mbedtls_memory_buffer_alloc_calloc(count: usize, size: usize) -> *mut c_void;
    pub(super) fn mbedtls_memory_buffer_alloc_release(pointer: *mut c_void);
    pub(super) fn mbedtls_memory_buffer_alloc_free();
    #[cfg(feature = "probe")]
    pub(super) fn mbedtls_memory_buffer_alloc_cur_get(bytes: *mut usize, blocks: *mut usize);
    pub(super) fn mbedtls_memory_buffer_alloc_header_size() -> usize;
    pub(super) fn calloc(count: usize, size: usize) -> *mut c_void;
    pub(super) fn free(pointer: *mut c_void);
    pub(super) fn mbedtls_platform_zeroize(buffer: *mut c_void, len: usize);
    pub(super) fn psa_crypto_init() -> c_int;
    pub(super) fn mbedtls_psa_crypto_free();
    pub(super) fn psa_generate_key(attributes: *const c_void, key: *mut u32) -> c_int;
    pub(super) fn psa_destroy_key(key: u32) -> c_int;
    pub(super) fn psa_random_reseed(personalization: *const u8, size: usize) -> c_int;
    pub(super) fn psa_reset_key_attributes(attributes: *mut c_void);
    pub(super) fn mbedtls_pk_init(p: *mut c_void);
    pub(super) fn mbedtls_pk_free(p: *mut c_void);
    pub(super) fn mbedtls_pk_wrap_psa(p: *mut c_void, key: u32) -> c_int;
    pub(super) fn mbedtls_x509write_csr_init(p: *mut c_void);
    pub(super) fn mbedtls_x509write_csr_free(p: *mut c_void);
    pub(super) fn mbedtls_x509write_csr_set_key(p: *mut c_void, key: *mut c_void);
    pub(super) fn tls_csr_set_md_alg(p: *mut c_void, algorithm: c_int);
    pub(super) fn mbedtls_x509write_csr_set_subject_name(
        p: *mut c_void,
        subject: *const c_char,
    ) -> c_int;
    pub(super) fn mbedtls_x509write_csr_pem(p: *mut c_void, output: *mut u8, size: usize) -> c_int;
}

pub(super) type SendCallback = unsafe extern "C" fn(*mut c_void, *const u8, usize) -> c_int;
pub(super) type RecvCallback = unsafe extern "C" fn(*mut c_void, *mut u8, usize) -> c_int;
pub(super) type TimedRecv = unsafe extern "C" fn(*mut c_void, *mut u8, usize, u32) -> c_int;
pub(super) type View = unsafe extern "C" fn(*mut c_void, *mut usize) -> *const u8;
unsafe extern "C" {
    pub(super) fn tls_ssl_size() -> usize;
    pub(super) fn tls_ssl_align() -> usize;
    pub(super) fn tls_config_size() -> usize;
    pub(super) fn tls_config_align() -> usize;
    pub(super) fn tls_crt_size() -> usize;
    pub(super) fn tls_crt_align() -> usize;
    pub(super) fn tls_crl_size() -> usize;
    pub(super) fn tls_crl_align() -> usize;
    pub(super) fn tls_server_endpoint() -> c_int;
    pub(super) fn tls_client_endpoint() -> c_int;
    pub(super) fn tls_verify_none() -> c_int;
    pub(super) fn tls_stream_transport() -> c_int;
    pub(super) fn tls_default_preset() -> c_int;
    pub(super) fn tls_verify_required() -> c_int;
    pub(super) fn tls_version12() -> c_int;
    pub(super) fn tls_version13() -> c_int;
    pub(super) fn tls_ssl_min_version(p: *mut c_void, version: c_int);
    pub(super) fn tls_ssl_max_version(p: *mut c_void, version: c_int);
    pub(super) fn tls_want_read() -> c_int;
    pub(super) fn tls_want_write() -> c_int;
    pub(super) fn tls_peer_closed() -> c_int;
    pub(super) fn tls_io_failure() -> c_int;
    pub(super) fn tls_handshake_over(p: *mut c_void) -> c_int;
    pub(super) fn tls_sign_usage() -> u32;
    pub(super) fn tls_ca_usage() -> u32;
    pub(super) fn tls_ecdsa_signature() -> c_int;
    pub(super) fn tls_crt_pk(p: *mut c_void) -> *mut c_void;
    pub(super) fn tls_crt_ca(p: *mut c_void) -> c_int;
    pub(super) fn tls_crt_usage(p: *mut c_void) -> u32;
    pub(super) fn tls_crt_sig_md(p: *mut c_void) -> c_int;
    pub(super) fn tls_crt_sig_pk(p: *mut c_void) -> c_int;
    pub(super) fn tls_crl_sig_md(p: *mut c_void) -> c_int;
    pub(super) fn tls_crl_sig_pk(p: *mut c_void) -> c_int;
    pub(super) fn tls_pk_restart_size() -> usize;
    pub(super) fn tls_pk_restart_align() -> usize;
    pub(super) fn tls_crt_restart_size() -> usize;
    pub(super) fn tls_crt_restart_align() -> usize;
    pub(super) fn mbedtls_pk_restart_init(p: *mut c_void);
    pub(super) fn mbedtls_pk_restart_free(p: *mut c_void);
    pub(super) fn mbedtls_x509_crt_restart_init(p: *mut c_void);
    pub(super) fn mbedtls_x509_crt_restart_free(p: *mut c_void);
    pub(super) fn psa_interruptible_get_max_ops() -> u32;
    pub(super) fn psa_interruptible_set_max_ops(ops: u32);
    pub(super) fn tls_ecc_in_progress() -> c_int;
    pub(super) fn tls_pk_verify_sha256(
        p: *mut c_void,
        hash: *const u8,
        hash_size: usize,
        signature: *const u8,
        signature_size: usize,
        restart: *mut c_void,
    ) -> c_int;
    pub(super) fn tls_crt_verify(
        leaf: *mut c_void,
        issuer: *mut c_void,
        flags: *mut u32,
        restart: *mut c_void,
    ) -> c_int;
    pub(super) fn tls_crt_from(p: *mut c_void) -> *const c_void;
    pub(super) fn tls_crt_until(p: *mut c_void) -> *const c_void;
    pub(super) fn tls_crl_from(p: *mut c_void) -> *const c_void;
    pub(super) fn tls_crl_until(p: *mut c_void) -> *const c_void;
    pub(super) fn tls_crt_raw(p: *mut c_void, size: *mut usize) -> *const u8;
    pub(super) fn tls_crt_public_key(p: *mut c_void, size: *mut usize) -> *const u8;
    pub(super) fn tls_crl_signed_bytes(p: *mut c_void, size: *mut usize) -> *const u8;
    pub(super) fn tls_crl_signature(p: *mut c_void, size: *mut usize) -> *const u8;
    pub(super) fn tls_crt_issuer(p: *mut c_void, size: *mut usize) -> *const u8;
    pub(super) fn tls_crt_subject(p: *mut c_void, size: *mut usize) -> *const u8;
    pub(super) fn tls_crt_eku(p: *mut c_void, size: *mut usize) -> *const u8;
    pub(super) fn tls_crt_eku_next(p: *mut c_void) -> *const c_void;
    pub(super) fn tls_crt_sans(p: *mut c_void) -> *const c_void;
    pub(super) fn tls_sequence_next(p: *const c_void) -> *const c_void;
    pub(super) fn tls_sequence_tag(p: *const c_void) -> c_int;
    pub(super) fn tls_sequence_bytes(p: *const c_void, size: *mut usize) -> *const u8;
    pub(super) fn tls_uri_tag() -> c_int;
    pub(super) fn tls_crl_raw(p: *mut c_void, size: *mut usize) -> *const u8;
    pub(super) fn tls_crl_issuer(p: *mut c_void, size: *mut usize) -> *const u8;
    pub(super) fn tls_peer_raw(p: *mut c_void, size: *mut usize) -> *const u8;
    pub(super) fn mbedtls_ssl_init(p: *mut c_void);
    pub(super) fn mbedtls_ssl_free(p: *mut c_void);
    pub(super) fn mbedtls_ssl_config_init(p: *mut c_void);
    pub(super) fn mbedtls_ssl_config_free(p: *mut c_void);
    pub(super) fn mbedtls_ssl_config_defaults(
        p: *mut c_void,
        endpoint: c_int,
        transport: c_int,
        preset: c_int,
    ) -> c_int;
    pub(super) fn mbedtls_ssl_conf_authmode(p: *mut c_void, mode: c_int);
    pub(super) fn mbedtls_ssl_conf_ca_chain(p: *mut c_void, issuer: *mut c_void, crl: *mut c_void);
    pub(super) fn mbedtls_ssl_conf_own_cert(
        p: *mut c_void,
        own: *mut c_void,
        key: *mut c_void,
    ) -> c_int;
    pub(super) fn mbedtls_ssl_setup(p: *mut c_void, config: *const c_void) -> c_int;
    pub(super) fn mbedtls_ssl_set_bio(
        p: *mut c_void,
        context: *mut c_void,
        send: Option<SendCallback>,
        recv: Option<RecvCallback>,
        timed: Option<TimedRecv>,
    );
    pub(super) fn mbedtls_ssl_handshake_step(p: *mut c_void) -> c_int;
    pub(super) fn mbedtls_ssl_get_verify_result(p: *const c_void) -> u32;
    pub(super) fn mbedtls_ssl_read(p: *mut c_void, output: *mut u8, size: usize) -> c_int;
    pub(super) fn mbedtls_ssl_write(p: *mut c_void, input: *const u8, size: usize) -> c_int;
    pub(super) fn mbedtls_ssl_close_notify(p: *mut c_void) -> c_int;
    pub(super) fn mbedtls_x509_crt_init(p: *mut c_void);
    pub(super) fn mbedtls_x509_crt_free(p: *mut c_void);
    pub(super) fn mbedtls_x509_crl_init(p: *mut c_void);
    pub(super) fn mbedtls_x509_crl_free(p: *mut c_void);
    pub(super) fn mbedtls_x509_crt_parse_der(
        p: *mut c_void,
        input: *const u8,
        size: usize,
    ) -> c_int;
    pub(super) fn mbedtls_x509_crl_parse_der(
        p: *mut c_void,
        input: *const u8,
        size: usize,
    ) -> c_int;
    pub(super) fn mbedtls_x509_time_is_past(p: *const c_void) -> c_int;
    pub(super) fn mbedtls_x509_time_is_future(p: *const c_void) -> c_int;
    pub(super) fn mbedtls_x509_crt_is_revoked(crt: *const c_void, crl: *const c_void) -> c_int;
    pub(super) fn mbedtls_pk_check_pair(public: *const c_void, private: *const c_void) -> c_int;
}

#[cfg(all(test, feature = "probe"))]
unsafe extern "C" {
    pub(super) fn psa_export_key(
        key: u32,
        output: *mut u8,
        size: usize,
        length: *mut usize,
    ) -> c_int;
    pub(super) fn tls_test_calloc(size: usize) -> *mut c_void;
    pub(super) fn tls_test_free(pointer: *mut c_void);
    pub(super) fn tls_test_export_usage() -> u32;
    pub(super) fn tls_test_entropy_probe(bits: *mut usize, output: *mut u8, size: usize) -> c_int;
}

#[cfg(all(test, feature = "probe", not(target_os = "nuttx")))]
unsafe extern "C" {
    pub(super) fn tls_test_clock_probe(expected: i64) -> c_int;
}

#[cfg(feature = "pairing")]
unsafe extern "C" {
    pub(super) fn psa_generate_random(output: *mut u8, length: usize) -> c_int;
    pub(super) fn tls_configure_pairing(
        config: *mut c_void,
        key: *const u8,
        length: usize,
    ) -> c_int;
    pub(super) fn tls_pairing_cipher(ssl: *mut c_void) -> bool;
}

#[cfg(test)]
unsafe extern "C" {
    pub(super) fn if_nametoindex(name: *const core::ffi::c_char) -> u32;
}
