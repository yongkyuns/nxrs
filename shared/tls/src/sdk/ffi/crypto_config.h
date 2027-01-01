/* Application identity crypto; distinct from vendor radio and boot graphs. */
#ifndef TLS_CRYPTO_CONFIG_H
#define TLS_CRYPTO_CONFIG_H
#define MBEDTLS_PLATFORM_C
#define MBEDTLS_PLATFORM_MEMORY
#define MBEDTLS_MEMORY_BUFFER_ALLOC_C
#define MBEDTLS_MEMORY_ALIGN_MULTIPLE 16
#ifdef NXRS_TLS_PROBE
#define MBEDTLS_MEMORY_DEBUG
#endif
#include <stddef.h>
void *tls_record_calloc(size_t count, size_t size);
void tls_record_free(void *pointer);
#define MBEDTLS_PLATFORM_CALLOC_MACRO tls_record_calloc
#define MBEDTLS_PLATFORM_FREE_MACRO tls_record_free
#include <time.h>
time_t tls_platform_time(time_t *output);
#define MBEDTLS_HAVE_TIME
#define MBEDTLS_HAVE_TIME_DATE
#define MBEDTLS_PLATFORM_TIME_MACRO tls_platform_time
#define MBEDTLS_PSA_CRYPTO_C
#define MBEDTLS_PSA_DRIVER_GET_ENTROPY
#define MBEDTLS_HMAC_DRBG_C
#define MBEDTLS_MD_C
#define PSA_WANT_ALG_HMAC 1
#define PSA_WANT_ALG_HKDF_EXTRACT 1
#define PSA_WANT_ALG_HKDF_EXPAND 1
#define PSA_WANT_ALG_TLS12_PRF 1
#define PSA_WANT_KEY_TYPE_HMAC 1
#define MBEDTLS_PSA_RNG_RESEED_INTERVAL 1024
/* One identity plus the enrolled media and short bootstrap TLS contexts. */
#define MBEDTLS_PSA_KEY_SLOT_COUNT 16
#define PSA_WANT_ALG_SHA_256 1
#ifdef NXRS_TLS_PAIRING
#define PSA_WANT_ALG_TLS12_PSK_TO_MS 1
#endif
#define PSA_WANT_ALG_ECDSA 1
#define PSA_WANT_ALG_ECDH 1
#define PSA_WANT_ALG_GCM 1
#define PSA_WANT_KEY_TYPE_AES 1
/* GCM uses forward AES for both directions; no ECB/CBC/key-wrap is enabled. */
#define MBEDTLS_BLOCK_CIPHER_NO_DECRYPT
/* Compute rotated table values while keeping the remaining lookup table in RAM. */
#define MBEDTLS_AES_FEWER_TABLES
#define PSA_WANT_KEY_TYPE_ECC_KEY_PAIR_DERIVE 1
#define PSA_WANT_KEY_TYPE_ECC_KEY_PAIR_BASIC 1
#define PSA_WANT_KEY_TYPE_ECC_KEY_PAIR_GENERATE 1
#define PSA_WANT_KEY_TYPE_ECC_PUBLIC_KEY 1
#define PSA_WANT_ECC_SECP_R1_256 1
/* Upstream fast prime reduction for the selected P-256 curve. */
#define MBEDTLS_ECP_NIST_OPTIM
#define MBEDTLS_ECP_RESTARTABLE
#define MBEDTLS_ASN1_PARSE_C
#define MBEDTLS_ASN1_WRITE_C
#define MBEDTLS_BASE64_C
#define MBEDTLS_PK_C
#define MBEDTLS_PK_PARSE_C
#define MBEDTLS_PK_WRITE_C
#define MBEDTLS_PEM_WRITE_C
#define MBEDTLS_PSA_CRYPTO_RNG_STRENGTH 256
#endif
