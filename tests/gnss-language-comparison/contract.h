#ifndef GNSS_LANGUAGE_CONTRACT_H
#define GNSS_LANGUAGE_CONTRACT_H
#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>

/* Test-only ABI. Pipeline behavior belongs in pipeline.c / pipeline.rs. */
enum { RESULT_OK, RESULT_INVALID, RESULT_UNSUPPORTED, RESULT_EXPIRED,
       RESULT_UNAVAILABLE, RESULT_IO, RESULT_CANCELLED, RESULT_TIMEOUT,
       RESULT_NOMEM, RESULT_BASELINE };
enum { ACQUIRE_DOWNLOAD, ACQUIRE_SAVE, ACQUIRE_CACHE };
enum { CACHE_NORMAL, CACHE_FAIL_SYNC, CACHE_FAIL_RENAME };

struct bench_case {
  uint32_t id;
  uint32_t product;
  uint32_t horizon;
  uint32_t max_bytes;
  uint32_t acquisition;
  uint32_t busy_polls;
  uint32_t cancel_after_tx; /* UINT32_MAX disables; zero cancels before UART. */
  uint32_t cache_fault;
  uint32_t fail_allocation;
  uint32_t fresh_error_ms;
  int64_t fresh_utc_ms;     /* Cache input; downloaded UTC comes from NXA1. */
  uint64_t fresh_observed_us;
  uint8_t format[4];
  uint32_t reserved;
  const char *cache_path;
  const char *temporary_path;
};

struct bench_report {
  uint32_t result;
  uint32_t quarantined;
  uint32_t cache_saved;
  uint32_t state_bytes;
  uint64_t request_started_us;
  uint64_t received_us;
  uint64_t initial_at_us;
  uint64_t initial_transport_us;
};

int aiding_run(const struct bench_case *, struct bench_report *);
void aiding_layout(uint32_t out[8]);
typedef int (*bench_run_fn)(const struct bench_case *, struct bench_report *);
typedef void (*bench_layout_fn)(uint32_t out[8]);
int bench_main(bench_run_fn run, bench_layout_fn layout);

/* Mechanical stream/clock/observation primitives only. Negative I/O returns
 * use bench_errno(), with the target's actual errno values. */
uint64_t bench_step(void); /* one logical millisecond per owner-loop turn */
uint64_t bench_now(void);
ssize_t bench_source_read(void *, size_t);
ssize_t bench_request_write(const void *, size_t);
int bench_request_flush(void);
ssize_t bench_uart_write(const void *, size_t);
int bench_errno(void);
void bench_payload_acquired(size_t);
void bench_payload_released(size_t);
void bench_observe(void);

/* Common fixture paths and transcript channels, identical in every image. */
#define BENCH_DIRECTORY "/tmp/aiding-language"
#define BENCH_SOURCE BENCH_DIRECTORY "/source"
#define BENCH_REQUEST BENCH_DIRECTORY "/request"
#define BENCH_UART BENCH_DIRECTORY "/uart"
#define BENCH_CACHE BENCH_DIRECTORY "/cache"
#define BENCH_TEMP BENCH_DIRECTORY "/cache.part"
#endif
