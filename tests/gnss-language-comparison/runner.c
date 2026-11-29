/* Common mechanical I/O, fixture and observation harness. No aiding policy. */
#define _POSIX_C_SOURCE 200809L
#include "contract.h"
#include "fixture_schema.h"
#include "fixtures.h"
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

#ifdef __NuttX__
struct ram_probe_heap_sample { size_t used, free, arena; };
struct ram_probe_stack_sample { size_t usable, observed; };
extern void ram_probe_heap(struct ram_probe_heap_sample *);
extern void ram_probe_stack(struct ram_probe_stack_sample *);
#elif defined(__GLIBC__)
#include <malloc.h>
#endif

#if defined(__GNUC__)
#define IO_BOUNDARY __attribute__((noinline, noclone))
#else
#define IO_BOUNDARY
#endif

struct observations {
  const struct bench_fixture *fixture;
  uint64_t now, first_request, last_source, first_uart_attempt, first_uart_accept;
  uint64_t heap_before, heap_after, heap_peak, stack_used, stack_usable;
  uint32_t steps, reads, request_writes, flushes, uart_writes;
  uint32_t max_read, max_io, step_io;
  uint32_t source_bytes, request_bytes, uart_bytes;
  uint32_t source_segment, source_repeat, source_offset;
  uint32_t allocs, frees, payload_peak, payload_live;
  int request_fd, uart_fd, last_error;
  bool jumped, measuring, violated;
};

static struct observations observed;

static void fatal(const char *reason)
{
  int error = errno;
  printf("BENCH_FATAL reason=%s errno=%d\n", reason, error);
  fflush(stdout);
  exit(97);
}

static uint64_t heap_used(void)
{
#ifdef __NuttX__
  struct ram_probe_heap_sample heap;
  ram_probe_heap(&heap);
  return (uint64_t)heap.used;
#elif defined(__GLIBC__) && __GLIBC_PREREQ(2, 33)
  struct mallinfo2 heap = mallinfo2();
  return (uint64_t)heap.uordblks;
#else
  return 0;
#endif
}

void bench_observe(void)
{
  if (!observed.measuring) return;
  uint64_t heap = heap_used();
  if (heap > observed.heap_peak) observed.heap_peak = heap;
}

static void observe_stack(void)
{
#ifdef __NuttX__
  struct ram_probe_stack_sample stack;
  ram_probe_stack(&stack);
  if ((uint64_t)stack.observed > observed.stack_used)
    observed.stack_used = (uint64_t)stack.observed;
  observed.stack_usable = (uint64_t)stack.usable;
#endif
}

IO_BOUNDARY uint64_t bench_now(void)
{
  return observed.now;
}

IO_BOUNDARY uint64_t bench_step(void)
{
  if (++observed.steps > 100000) fatal("owner_turn_limit");
  observed.step_io = 0;
  uint64_t advance = observed.fixture->tick_us;
  if (!observed.jumped && observed.fixture->clock_jump_after_tx != UINT32_MAX &&
      observed.uart_bytes >= observed.fixture->clock_jump_after_tx) {
    advance += observed.fixture->clock_jump_us;
    observed.jumped = true;
  }
  if (advance > UINT64_MAX - observed.now) fatal("clock_overflow");
  observed.now += advance;
  return observed.now;
}

static void io_attempt(void)
{
  if (!observed.measuring) return;
  if (observed.steps == 0) observed.violated = true;
  ++observed.step_io;
  if (observed.step_io > observed.max_io) observed.max_io = observed.step_io;
}

static ssize_t io_result(ssize_t result, int error)
{
  observed.last_error = error;
  bench_observe();
  return result;
}

IO_BOUNDARY int bench_errno(void)
{
  return observed.last_error;
}

static bool periodic(uint32_t count, uint32_t every)
{
  return every != 0 && count % every == 0;
}

static bool reached(uint32_t offset, uint32_t limit)
{
  return limit != UINT32_MAX && offset >= limit;
}

static size_t clip_threshold(size_t length, uint32_t offset, uint32_t limit)
{
  if (limit != UINT32_MAX && offset < limit && length > limit - offset)
    return limit - offset;
  return length;
}

IO_BOUNDARY ssize_t bench_source_read(void *buffer, size_t length)
{
  if (length == 0) return 0;
  io_attempt();
  ++observed.reads;
  if (length > UINT32_MAX) fatal("read_size");
  if (length > observed.max_read) observed.max_read = (uint32_t)length;
  const struct bench_fixture *f = observed.fixture;
  if (periodic(observed.reads, f->read_intr_every)) return io_result(-1, EINTR);
  if (periodic(observed.reads, f->read_block_every)) return io_result(-1, EAGAIN);
  if (reached(observed.source_bytes, f->source_fail_after)) return io_result(-1, EIO);
  if (reached(observed.source_bytes, f->source_stall_after)) return io_result(-1, EAGAIN);
  if (length > f->source_chunk) length = f->source_chunk;
  length = clip_threshold(length, observed.source_bytes, f->source_fail_after);
  length = clip_threshold(length, observed.source_bytes, f->source_stall_after);
  uint8_t *out = buffer;
  size_t done = 0;
  while (done < length && observed.source_segment < f->source_count) {
    const struct bench_segment *s = &f->source[observed.source_segment];
    if (s->length == 0 || s->repeat == 0) {
      ++observed.source_segment;
      observed.source_repeat = observed.source_offset = 0;
      continue;
    }
    size_t take = s->length - observed.source_offset;
    if (take > length - done) take = length - done;
    memcpy(out + done, s->data + observed.source_offset, take);
    done += take;
    observed.source_offset += (uint32_t)take;
    if (observed.source_offset == s->length) {
      observed.source_offset = 0;
      if (++observed.source_repeat == s->repeat) {
        observed.source_repeat = 0;
        ++observed.source_segment;
      }
    }
  }
  if (done > UINT32_MAX - observed.source_bytes) fatal("source_count_overflow");
  observed.source_bytes += (uint32_t)done;
  if (done) observed.last_source = observed.now;
  return io_result((ssize_t)done, 0);
}

IO_BOUNDARY ssize_t bench_request_write(const void *bytes, size_t length)
{
  if (length == 0) return 0;
  io_attempt();
  if (++observed.request_writes == 1) observed.first_request = observed.now;
  const struct bench_fixture *f = observed.fixture;
  if (periodic(observed.request_writes, f->request_intr_every)) return io_result(-1, EINTR);
  if (periodic(observed.request_writes, f->request_block_every)) return io_result(-1, EAGAIN);
  if (length > f->request_chunk) length = f->request_chunk;
  ssize_t result = write(observed.request_fd, bytes, length);
  int error = result < 0 ? errno : 0;
  if (result > 0) {
    if ((uint64_t)result > UINT32_MAX - observed.request_bytes) fatal("request_count_overflow");
    observed.request_bytes += (uint32_t)result;
  }
  return io_result(result, error);
}

IO_BOUNDARY int bench_request_flush(void)
{
  io_attempt();
  ++observed.flushes;
  if (observed.flushes <= observed.fixture->flush_blocks)
    return (int)io_result(-1, EAGAIN);
  return (int)io_result(0, 0);
}

IO_BOUNDARY ssize_t bench_uart_write(const void *bytes, size_t length)
{
  if (length == 0) return 0;
  io_attempt();
  if (++observed.uart_writes == 1) observed.first_uart_attempt = observed.now;
  const struct bench_fixture *f = observed.fixture;
  if (periodic(observed.uart_writes, f->uart_intr_every)) return io_result(-1, EINTR);
  if (periodic(observed.uart_writes, f->uart_block_every)) return io_result(-1, EAGAIN);
  if (reached(observed.uart_bytes, f->uart_fail_after)) return io_result(-1, EIO);
  if (reached(observed.uart_bytes, f->uart_stall_after)) return io_result(-1, EAGAIN);
  if (reached(observed.uart_bytes, f->uart_zero_after)) return io_result(0, 0);
  if (length > f->uart_chunk) length = f->uart_chunk;
  length = clip_threshold(length, observed.uart_bytes, f->uart_fail_after);
  length = clip_threshold(length, observed.uart_bytes, f->uart_stall_after);
  length = clip_threshold(length, observed.uart_bytes, f->uart_zero_after);
  ssize_t result = write(observed.uart_fd, bytes, length);
  int error = result < 0 ? errno : 0;
  if (result > 0) {
    if (observed.uart_bytes == 0) observed.first_uart_accept = observed.now;
    if ((uint64_t)result > UINT32_MAX - observed.uart_bytes) fatal("uart_count_overflow");
    observed.uart_bytes += (uint32_t)result;
  }
  return io_result(result, error);
}

IO_BOUNDARY void bench_payload_acquired(size_t size)
{
  if (!observed.measuring && size == 0) return;
  if (size == 0 || size > UINT32_MAX || observed.payload_live != 0)
    fatal("payload_acquisition");
  ++observed.allocs;
  observed.payload_live = (uint32_t)size;
  if (size > observed.payload_peak) observed.payload_peak = (uint32_t)size;
  bench_observe();
}

IO_BOUNDARY void bench_payload_released(size_t size)
{
  if (!observed.measuring && size == 0) return;
  if (size == 0 || size != observed.payload_live) fatal("payload_release");
  ++observed.frees;
  observed.payload_live = 0;
  bench_observe();
}

static bool write_bytes(int fd, const uint8_t *data, size_t length)
{
  while (length) {
    ssize_t n = write(fd, data, length);
    if (n < 0 && errno == EINTR) continue;
    if (n <= 0) return false;
    data += (size_t)n;
    length -= (size_t)n;
  }
  return true;
}

static bool seed_file(const char *path, const struct bench_segment *segments, uint32_t count)
{
  if (count == 0) return true;
  int fd = open(path, O_WRONLY | O_CREAT | O_EXCL, 0666);
  if (fd < 0) return false;
  bool ok = true;
  for (uint32_t i = 0; i < count && ok; ++i)
    for (uint32_t repeat = 0; repeat < segments[i].repeat && ok; ++repeat)
      ok = write_bytes(fd, segments[i].data, segments[i].length);
  if (close(fd) != 0) ok = false;
  return ok;
}

static void remove_owned_files(void)
{
  (void)unlink(BENCH_REQUEST);
  (void)unlink(BENCH_UART);
  (void)unlink(BENCH_CACHE);
  (void)unlink(BENCH_TEMP);
}

static bool capture_bytes(uint32_t id, const char *channel, const char *path)
{
  int fd = open(path, O_RDONLY);
  if (fd < 0) return errno == ENOENT;
  uint8_t bytes[64];
  uint32_t offset = 0;
  bool ok = true;
  for (;;) {
    ssize_t length = read(fd, bytes, sizeof bytes);
    if (length < 0 && errno == EINTR) continue;
    if (length < 0) { ok = false; break; }
    if (length == 0) break;
    printf("BENCH_BYTES id=%" PRIu32 " channel=%s offset=%" PRIu32 " hex=", id, channel, offset);
    for (ssize_t i = 0; i < length; ++i) printf("%02x", (unsigned)bytes[i]);
    putchar('\n');
    offset += (uint32_t)length;
  }
  if (close(fd) != 0) ok = false;
  return ok;
}

static uint64_t real_time_us(void)
{
  struct timespec ts;
  if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0 || ts.tv_sec < 0 || ts.tv_nsec < 0)
    fatal("monotonic_clock");
  return (uint64_t)ts.tv_sec * UINT64_C(1000000) + (uint64_t)ts.tv_nsec / 1000;
}

static bool check_layout(bench_layout_fn layout)
{
  uint32_t expected[8] = {
    (uint32_t)sizeof(struct bench_case), (uint32_t)_Alignof(struct bench_case),
    (uint32_t)sizeof(struct bench_report), (uint32_t)_Alignof(struct bench_report),
    (uint32_t)offsetof(struct bench_case, fresh_utc_ms),
    (uint32_t)offsetof(struct bench_case, cache_path),
    (uint32_t)offsetof(struct bench_report, request_started_us),
    (uint32_t)offsetof(struct bench_report, initial_transport_us)
  };
  uint32_t actual[8] = {0};
  layout(actual);
  printf("BENCH_LAYOUT pointer_bytes=%u expected=", (unsigned)sizeof(void *));
  for (unsigned i = 0; i < 8; ++i) printf("%s%" PRIu32, i ? "," : "", expected[i]);
  printf(" actual=");
  for (unsigned i = 0; i < 8; ++i) printf("%s%" PRIu32, i ? "," : "", actual[i]);
  putchar('\n');
  return memcmp(expected, actual, sizeof expected) == 0;
}

static void report_result(const struct bench_case *c, const struct bench_report *r, uint64_t elapsed)
{
  printf("BENCH_RESULT id=%" PRIu32 " result=%" PRIu32 " quarantine=%" PRIu32
         " cache_saved=%" PRIu32 " state_bytes=%" PRIu32
         " started_us=%" PRIu64 " received_us=%" PRIu64
         " initial_us=%" PRIu64 " transport_us=%" PRIu64
         " steps=%" PRIu32 " reads=%" PRIu32 " request_writes=%" PRIu32
         " flushes=%" PRIu32 " uart_writes=%" PRIu32
         " max_read=%" PRIu32 " max_io=%" PRIu32 " source_bytes=%" PRIu32
         " request_bytes=%" PRIu32 " uart_bytes=%" PRIu32
         " first_request_us=%" PRIu64 " last_source_us=%" PRIu64
         " first_uart_attempt_us=%" PRIu64 " first_uart_accept_us=%" PRIu64
         " allocs=%" PRIu32 " frees=%" PRIu32 " payload_peak=%" PRIu32
         " payload_live=%" PRIu32 " heap_before=%" PRIu64 " heap_after=%" PRIu64
         " heap_peak=%" PRIu64 " stack_used=%" PRIu64 " stack_usable=%" PRIu64
         " elapsed_us=%" PRIu64 "\n",
         c->id, r->result, r->quarantined, r->cache_saved, r->state_bytes,
         r->request_started_us, r->received_us, r->initial_at_us, r->initial_transport_us,
         observed.steps, observed.reads, observed.request_writes, observed.flushes,
         observed.uart_writes, observed.max_read, observed.max_io, observed.source_bytes,
         observed.request_bytes, observed.uart_bytes, observed.first_request,
         observed.last_source, observed.first_uart_attempt, observed.first_uart_accept,
         observed.allocs, observed.frees, observed.payload_peak, observed.payload_live,
         observed.heap_before, observed.heap_after, observed.heap_peak,
         observed.stack_used, observed.stack_usable, elapsed);
}

int bench_main(bench_run_fn run, bench_layout_fn layout)
{
  if (!check_layout(layout)) {
    puts("BENCH_END cases=0 failed=1");
    return 1;
  }
  /* The pinned NuttX board/profile mounts /tmp tmpfs during bringup.
   * The mkdir/open checks verify writable fixture setup. */
  if (mkdir(BENCH_DIRECTORY, 0777) != 0 && errno != EEXIST) fatal("fixture_directory");
  uint32_t failed = 0;
  for (uint32_t i = 0; i < FIXTURE_COUNT; ++i) {
    const struct bench_fixture *f = &fixtures[i];
    if (!f->tick_us || !f->source_chunk || !f->request_chunk || !f->uart_chunk)
      fatal("fixture_zero_chunk_or_tick");
    remove_owned_files();
    if (!seed_file(BENCH_CACHE, f->cache, f->cache_count) ||
        !seed_file(BENCH_TEMP, f->temporary, f->temporary_count)) fatal("fixture_seed");
    memset(&observed, 0, sizeof observed);
    observed.fixture = f;
    observed.request_fd = open(BENCH_REQUEST, O_WRONLY | O_CREAT | O_EXCL, 0666);
    observed.uart_fd = open(BENCH_UART, O_WRONLY | O_CREAT | O_EXCL, 0666);
    if (observed.request_fd < 0 || observed.uart_fd < 0) fatal("capture_open");
    /* Runtime zero length + explicit call boundaries retain identical adapters
     * in the empty controls without executing any aiding algorithm. */
    volatile size_t empty = 0;
    uint8_t unused = 0;
    (void)bench_source_read(&unused, empty);
    (void)bench_request_write(&unused, empty);
    (void)bench_uart_write(&unused, empty);
    (void)bench_request_flush();
    bench_payload_acquired(empty);
    bench_payload_released(empty);
    (void)bench_step();
    volatile uint64_t warmup_now = bench_now();
    volatile int warmup_error = bench_errno();
    (void)warmup_now;
    (void)warmup_error;
    int request_fd = observed.request_fd, uart_fd = observed.uart_fd;
    memset(&observed, 0, sizeof observed);
    observed.fixture = f;
    observed.request_fd = request_fd;
    observed.uart_fd = uart_fd;
    observed.now = UINT64_C(1000000);
    observed.heap_before = observed.heap_peak = heap_used();
    struct bench_report result = {0};
    uint64_t started = real_time_us();
    observed.measuring = true;
    int status = run(&f->input, &result);
    uint64_t finished = real_time_us();
    bench_observe();
    observe_stack();
    observed.heap_after = heap_used();
    observed.measuring = false;
    if (finished < started) fatal("monotonic_regression");
    if (status != 0 || observed.violated || observed.max_io > 1 ||
        observed.max_read > 1024 || observed.payload_live != 0 ||
        observed.allocs != observed.frees) ++failed;
    int request_close = close(observed.request_fd);
    int uart_close = close(observed.uart_fd);
    if (request_close != 0 || uart_close != 0) ++failed;
    report_result(&f->input, &result, finished - started);
    if (!capture_bytes(f->input.id, "request", BENCH_REQUEST) ||
        !capture_bytes(f->input.id, "uart", BENCH_UART) ||
        !capture_bytes(f->input.id, "cache", BENCH_CACHE)) ++failed;
    remove_owned_files();
  }
  (void)rmdir(BENCH_DIRECTORY);
  printf("BENCH_END cases=%u failed=%" PRIu32 "\n", (unsigned)FIXTURE_COUNT, failed);
  return failed != 0;
}
