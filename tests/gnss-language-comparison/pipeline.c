/* Independent C implementation of CONTRACT.md. This file is test-only. */
#include "contract.h"
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define DOWNLOAD_US UINT64_C(45000000)
#define TRANSACTION_US UINT64_C(30000000)
#define FRAME_US UINT64_C(1000000)
#define HOLDOVER_US UINT64_C(12000000)
#define DAY_MS INT64_C(86400000)
#define UTC_MIN_MS INT64_C(946684800000)
#define UTC_MAX_MS INT64_C(4102444800000)

struct time_sample {
  int64_t utc_ms;
  uint64_t observed_us;
  uint64_t error_ns;
};

/* The one transaction owns its payload throughout source, admission and TX.
 * Download/cache headers and arithmetic temporaries are ordinary call frames. */
struct transaction {
  uint8_t *data;
  size_t length;
  struct time_sample time;
  uint64_t deadline;
  uint64_t frame_deadline;
  uint64_t wait_until;
  uint64_t queued_until;
  size_t frame_start;
  size_t frame_end;
  size_t written;
  size_t total_written;
  uint8_t initial[32];
  uint8_t date[3];
  bool initial_frame;
};

void aiding_layout(uint32_t out[8])
{
  out[0] = (uint32_t)sizeof(struct bench_case);
  out[1] = (uint32_t)_Alignof(struct bench_case);
  out[2] = (uint32_t)sizeof(struct bench_report);
  out[3] = (uint32_t)_Alignof(struct bench_report);
  out[4] = (uint32_t)offsetof(struct bench_case, fresh_utc_ms);
  out[5] = (uint32_t)offsetof(struct bench_case, cache_path);
  out[6] = (uint32_t)offsetof(struct bench_report, request_started_us);
  out[7] = (uint32_t)offsetof(struct bench_report, initial_transport_us);
}

static bool add_u64(uint64_t a, uint64_t b, uint64_t *out)
{
  if (b > UINT64_MAX - a) return false;
  *out = a + b;
  return true;
}

static bool mul_u64(uint64_t a, uint64_t b, uint64_t *out)
{
  if (b != 0 && a > UINT64_MAX / b) return false;
  *out = a * b;
  return true;
}

static uint64_t ceil_div(uint64_t n, uint64_t d)
{
  return n / d + (n % d != 0);
}

static uint32_t be32(const uint8_t *p)
{
  return (uint32_t)p[0] << 24 | (uint32_t)p[1] << 16 |
         (uint32_t)p[2] << 8 | p[3];
}

static uint64_t be64(const uint8_t *p)
{
  return (uint64_t)be32(p) << 32 | be32(p + 4);
}

static void put_be32(uint8_t *p, uint32_t n)
{
  p[0] = (uint8_t)(n >> 24); p[1] = (uint8_t)(n >> 16);
  p[2] = (uint8_t)(n >> 8); p[3] = (uint8_t)n;
}

static void put_le16(uint8_t *p, uint16_t n)
{
  p[0] = (uint8_t)n; p[1] = (uint8_t)(n >> 8);
}

static void put_le32(uint8_t *p, uint32_t n)
{
  p[0] = (uint8_t)n; p[1] = (uint8_t)(n >> 8);
  p[2] = (uint8_t)(n >> 16); p[3] = (uint8_t)(n >> 24);
}

static bool retry_io(int error)
{
  return error == EAGAIN || error == EINTR;
}

static int allocate_payload(struct transaction *t, const struct bench_case *c,
                            size_t length)
{
  if (c->fail_allocation) return RESULT_NOMEM;
  t->data = calloc(length, 1);
  if (!t->data) return RESULT_NOMEM;
  t->length = length;
  bench_payload_acquired(length);
  return RESULT_OK;
}

static void release_payload(struct transaction *t)
{
  if (t->data) {
    bench_payload_released(t->length);
    free(t->data);
    t->data = NULL;
  }
}

static int validate_request(const struct bench_case *c)
{
  if (c->product > 1 || c->horizon > UINT8_MAX || c->max_bytes == 0 ||
      c->max_bytes > 65536 || (c->product == 0 ? c->horizon != 0 : c->horizon == 0))
    return RESULT_INVALID;
  return RESULT_OK;
}

static void request_bytes(const struct bench_case *c, uint8_t request[13])
{
  memcpy(request, "NXA1", 4);
  memcpy(request + 4, c->format, 4);
  request[8] = (uint8_t)c->product;
  request[9] = (uint8_t)c->horizon;
  request[10] = (uint8_t)(c->max_bytes >> 16);
  request[11] = (uint8_t)(c->max_bytes >> 8);
  request[12] = (uint8_t)c->max_bytes;
}

static int decode_header(struct transaction *t, const struct bench_case *c,
                         const uint8_t header[26])
{
  if (memcmp(header, "NXA1", 4) || memcmp(header + 5, c->format, 4) ||
      header[9] != c->product) return RESULT_INVALID;
  if (header[4]) {
    for (size_t i = 10; i < 26; ++i)
      if (header[i]) return RESULT_INVALID;
    return RESULT_UNAVAILABLE;
  }
  uint32_t length = be32(header + 22);
  if (length == 0 || length > c->max_bytes) return RESULT_INVALID;
  /* Decode signed two's-complement input without implementation-defined
   * uint64_t-to-int64_t conversion for values above INT64_MAX. */
  uint64_t wire_utc = be64(header + 10);
  t->time.utc_ms = wire_utc <= INT64_MAX ? (int64_t)wire_utc :
                  -1 - (int64_t)(UINT64_MAX - wire_utc);
  t->time.error_ns = (uint64_t)be32(header + 18) * UINT64_C(1000000);
  return allocate_payload(t, c, length);
}

static int download(struct transaction *t, const struct bench_case *c,
                    struct bench_report *report)
{
  uint8_t request[13], header[26];
  size_t written = 0, header_read = 0, body_read = 0;
  bool flushed = false, started = false;
  uint64_t deadline = 0;
  request_bytes(c, request);
  int result;
  for (;;) {
    uint64_t now = bench_step();
    if (!started) {
      report->request_started_us = now;
      started = true;
      if (!add_u64(now, DOWNLOAD_US, &deadline)) return RESULT_INVALID;
    }
    if (now >= deadline) return RESULT_TIMEOUT;
    if (written < sizeof request) {
      size_t remaining = sizeof request - written;
      ssize_t n = bench_request_write(request + written, remaining);
      if (n < 0) {
        if (!retry_io(bench_errno())) return RESULT_IO;
      } else if (n == 0 || (size_t)n > remaining) return RESULT_IO;
      else written += (size_t)n;
      continue;
    }
    if (!flushed) {
      if (bench_request_flush() == 0) flushed = true;
      else if (!retry_io(bench_errno())) return RESULT_IO;
      continue;
    }
    if (header_read < sizeof header) {
      size_t remaining = sizeof header - header_read;
      ssize_t n = bench_source_read(header + header_read, remaining);
      if (n < 0) {
        if (!retry_io(bench_errno())) return RESULT_IO;
      } else if (n == 0 || (size_t)n > remaining) return RESULT_IO;
      else {
        header_read += (size_t)n;
        if (header_read == sizeof header) {
          result = decode_header(t, c, header);
          if (result != RESULT_OK) return result;
        }
      }
      continue;
    }
    size_t remaining = t->length - body_read;
    if (remaining > 1024) remaining = 1024;
    ssize_t n = bench_source_read(t->data + body_read, remaining);
    if (n < 0) {
      if (!retry_io(bench_errno())) return RESULT_IO;
      continue;
    }
    if (n == 0 || (size_t)n > remaining) return RESULT_IO;
    body_read += (size_t)n;
    if (body_read == t->length) {
      uint64_t elapsed, delay, delay_ns;
      report->received_us = now;
      t->time.observed_us = now;
      if (now < report->request_started_us ||
          !add_u64(now - report->request_started_us, 1000, &elapsed) ||
          !add_u64(elapsed, ceil_div(elapsed, 1000), &delay) ||
          !mul_u64(delay, 1000, &delay_ns) ||
          !add_u64(t->time.error_ns, delay_ns, &t->time.error_ns))
        return RESULT_INVALID;
      return RESULT_OK;
    }
  }
}

static uint32_t crc_update(uint32_t crc, const uint8_t *bytes, size_t length)
{
  for (size_t i = 0; i < length; ++i) {
    crc ^= bytes[i];
    for (unsigned bit = 0; bit < 8; ++bit)
      crc = crc >> 1 ^ (UINT32_C(0xedb88320) & (0u - (crc & 1u)));
  }
  return crc;
}

static int read_exact(int fd, uint8_t *out, size_t length)
{
  size_t done = 0;
  while (done < length) {
    ssize_t n = read(fd, out + done, length - done);
    if (n < 0) {
      if (errno == EINTR) continue;
      return RESULT_IO;
    }
    if (n == 0) return RESULT_INVALID;
    done += (size_t)n;
  }
  return RESULT_OK;
}

static int write_all(int fd, const uint8_t *bytes, size_t length)
{
  size_t done = 0;
  while (done < length) {
    ssize_t n = write(fd, bytes + done, length - done);
    if (n < 0) {
      if (errno == EINTR) continue;
      return RESULT_IO;
    }
    if (n == 0) return RESULT_IO;
    done += (size_t)n;
  }
  return RESULT_OK;
}

static int load_cache(struct transaction *t, const struct bench_case *c)
{
  if (c->product != 1) return RESULT_INVALID;
  uint8_t header[18], trailing;
  int fd = open(c->cache_path, O_RDONLY);
  if (fd < 0) return RESULT_IO;
  int result = read_exact(fd, header, sizeof header);
  if (result != RESULT_OK) goto done;
  if (memcmp(header, "NXAC\1", 5) ||
      memcmp(header + 5, c->format, 4) || header[9] != 1) {
    result = RESULT_INVALID;
    goto done;
  }
  uint32_t length = be32(header + 10);
  if (length == 0 || length > c->max_bytes) {
    result = RESULT_INVALID;
    goto done;
  }
  result = allocate_payload(t, c, length);
  if (result != RESULT_OK) goto done;
  result = read_exact(fd, t->data, t->length);
  if (result != RESULT_OK) goto done;
  ssize_t n;
  do { n = read(fd, &trailing, 1); } while (n < 0 && errno == EINTR);
  if (n < 0) result = RESULT_IO;
  else if (n != 0 || ~crc_update(crc_update(UINT32_MAX, header, 14),
                               t->data, t->length) != be32(header + 14))
    result = RESULT_INVALID;
done:
  /* Like Rust File::drop, cleanup cannot report a close error. */
  (void)close(fd);
  return result;
}

static int save_cache(const struct transaction *t, const struct bench_case *c)
{
  if (c->product != 1) return RESULT_INVALID;
  uint8_t header[18];
  memcpy(header, "NXAC\1", 5);
  memcpy(header + 5, c->format, 4);
  header[9] = 1;
  put_be32(header + 10, (uint32_t)t->length);
  put_be32(header + 14, ~crc_update(crc_update(UINT32_MAX, header, 14),
                                  t->data, t->length));
  if (unlink(c->temporary_path) != 0 && errno != ENOENT) return RESULT_IO;
  int fd = open(c->temporary_path, O_WRONLY | O_CREAT | O_EXCL, 0666);
  if (fd < 0) return RESULT_IO;
  int result = write_all(fd, header, sizeof header);
  if (result == RESULT_OK) result = write_all(fd, t->data, t->length);
  if (result == RESULT_OK && (c->cache_fault == CACHE_FAIL_SYNC || fsync(fd) != 0))
    result = RESULT_IO;
  (void)close(fd);
  if (result == RESULT_OK && (c->cache_fault == CACHE_FAIL_RENAME ||
                              rename(c->temporary_path, c->cache_path) != 0))
    result = RESULT_IO;
  if (result != RESULT_OK) (void)unlink(c->temporary_path);
  return result;
}

static int time_at(const struct time_sample *time, uint64_t now,
                   int64_t *utc_ms, uint64_t *error_ns)
{
  if (time->utc_ms < UTC_MIN_MS || time->utc_ms >= UTC_MAX_MS ||
      now < time->observed_us) return RESULT_INVALID;
  uint64_t age = now - time->observed_us;
  if (age > HOLDOVER_US) return RESULT_EXPIRED;
  /* age is bounded above, so division conversion and fractional product fit. */
  if (time->utc_ms > INT64_MAX - (int64_t)(age / 1000)) return RESULT_INVALID;
  *utc_ms = time->utc_ms + (int64_t)(age / 1000);
  if (*utc_ms >= UTC_MAX_MS ||
      !add_u64(time->error_ns, age, error_ns) ||
      !add_u64(*error_ns, (age % 1000) * 1000, error_ns)) return RESULT_INVALID;
  return RESULT_OK;
}

static void calendar(uint64_t unix_days, uint16_t *year, uint8_t *month, uint8_t *day)
{
  /* Callers admit only 2000..2099 UTC; all intermediate values fit i32. */
  int32_t days = (int32_t)unix_days + 719468;
  int32_t era = days / 146097;
  int32_t doe = days % 146097;
  int32_t yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
  int32_t doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
  int32_t mp = (5 * doy + 2) / 153;
  int32_t m = mp + (mp < 10 ? 3 : -9);
  *day = (uint8_t)(doy - (153 * mp + 2) / 5 + 1);
  *month = (uint8_t)m;
  *year = (uint16_t)(yoe + era * 400 + (m <= 2));
}

static int current_day(const struct time_sample *time, uint64_t now,
                       uint64_t transport, uint8_t date[3])
{
  uint64_t latest, error, late_error;
  int64_t utc, late_utc;
  if (!add_u64(now, transport, &latest)) return RESULT_INVALID;
  int result = time_at(time, now, &utc, &error);
  if (result != RESULT_OK) return result;
  result = time_at(time, latest, &late_utc, &late_error);
  if (result != RESULT_OK) return result;
  uint64_t early_ms = ceil_div(error, 1000000) + 1;
  uint64_t late_ms = ceil_div(late_error, 1000000) + 1;
  /* The allowed UTC/error fields keep these endpoints positive. These checks
   * also make the signed conversions and addition explicit. */
  if (early_ms > (uint64_t)utc || late_ms > (uint64_t)(INT64_MAX - late_utc))
    return RESULT_INVALID;
  if ((utc - (int64_t)early_ms) / DAY_MS !=
      (late_utc + (int64_t)late_ms) / DAY_MS) return RESULT_INVALID;
  uint16_t year;
  calendar((uint64_t)utc / (uint64_t)DAY_MS, &year, &date[1], &date[2]);
  date[0] = (uint8_t)(year - 2000);
  return RESULT_OK;
}

static bool valid_date(unsigned year, unsigned month, unsigned day)
{
  unsigned days;
  switch (month) {
    case 1: case 3: case 5: case 7: case 8: case 10: case 12: days = 31; break;
    case 4: case 6: case 9: case 11: days = 30; break;
    case 2: days = (year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)) ? 29 : 28; break;
    default: return false;
  }
  return day != 0 && day <= days;
}

static bool unique_sv(uint32_t *seen, unsigned sv)
{
  uint32_t bit = UINT32_C(1) << (sv - 1);
  if (*seen & bit) return false;
  *seen |= bit;
  return true;
}

static bool checksum_valid(const uint8_t *frame, size_t payload_length)
{
  uint8_t a = 0, b = 0;
  for (size_t i = 2; i < payload_length + 6; ++i) {
    a = (uint8_t)(a + frame[i]);
    b = (uint8_t)(b + a);
  }
  return frame[payload_length + 6] == a && frame[payload_length + 7] == b;
}

static int validate_payload(const struct transaction *t, const struct bench_case *c)
{
  uint32_t orbital = 0, almanac = 0;
  uint8_t support = 0;
  size_t offset = 0;
  while (offset < t->length) {
    const uint8_t *f = t->data + offset;
    size_t remaining = t->length - offset;
    if (remaining < 8 || f[0] != 0xb5 || f[1] != 0x62) return RESULT_INVALID;
    size_t length = (size_t)f[4] | (size_t)f[5] << 8;
    if (length > remaining - 8 || !checksum_valid(f, length)) return RESULT_INVALID;
    if (f[2] != 0x13) return RESULT_UNSUPPORTED;
    if (length < 2) return RESULT_INVALID;
    const uint8_t *p = f + 6;
    if (p[1] != 0) return RESULT_UNSUPPORTED;
    size_t expected;
    bool has_sv = false;
    if (f[3] == 0x40 && p[0] == 0x10) expected = 24;
    else if (f[3] == 0 && p[0] == 1 && c->product == 0) { expected = 68; has_sv = true; }
    else if (f[3] == 0 && p[0] == 2) { expected = 36; has_sv = true; }
    else if (f[3] == 0 && p[0] == 4 && c->product == 0) expected = 40;
    else if (f[3] == 0 && p[0] == 5 && c->product == 0) expected = 20;
    else if (f[3] == 0 && p[0] == 6 && c->product == 0) expected = 16;
    else if (f[3] == 0x20 && p[0] == 0 && c->product == 1) { expected = 76; has_sv = true; }
    else return RESULT_UNSUPPORTED;
    if (length != expected || (has_sv && (p[2] == 0 || p[2] > 32))) return RESULT_INVALID;
    if (f[3] == 0) {
      if (p[0] == 1 && !unique_sv(&orbital, p[2])) return RESULT_INVALID;
      if (p[0] == 2 && !unique_sv(&almanac, p[2])) return RESULT_INVALID;
      if (p[0] >= 4) {
        uint8_t bit = (uint8_t)(1u << p[0]);
        if (support & bit) return RESULT_INVALID;
        support |= bit;
      }
    } else if (f[3] == 0x20) {
      if (p[3] != 0) return RESULT_UNSUPPORTED;
      if (!valid_date(2000u + p[4], p[5], p[6])) return RESULT_INVALID;
      if (!memcmp(p + 4, t->date, 3) && !unique_sv(&orbital, p[2])) return RESULT_INVALID;
    }
    offset += length + 8;
  }
  if (orbital == 0) return c->product == 0 ? RESULT_INVALID : RESULT_EXPIRED;
  return RESULT_OK;
}

static int make_initial(struct transaction *t, uint64_t now, uint64_t transport)
{
  uint64_t latest, error, future_error, transport_ns, accuracy;
  int64_t utc, future_utc;
  if (!add_u64(now, transport, &latest)) return RESULT_INVALID;
  int result = time_at(&t->time, now, &utc, &error);
  if (result != RESULT_OK) return result;
  result = time_at(&t->time, latest, &future_utc, &future_error);
  if (result != RESULT_OK) return result;
  if (!mul_u64(transport, 1000, &transport_ns) ||
      !add_u64(future_error, transport_ns, &accuracy) ||
      !add_u64(accuracy, 1000000, &accuracy) || accuracy / 1000000000 > UINT16_MAX)
    return RESULT_INVALID;
  (void)error;
  (void)future_utc;
  memset(t->initial, 0, sizeof t->initial);
  memcpy(t->initial, "\265\142\023\100\030\000", 6);
  uint8_t *p = t->initial + 6;
  p[0] = 0x10; p[3] = 0x80;
  uint16_t year;
  uint8_t month, day;
  calendar((uint64_t)utc / (uint64_t)DAY_MS, &year, &month, &day);
  put_le16(p + 4, year); p[6] = month; p[7] = day;
  uint32_t seconds = (uint32_t)((uint64_t)utc / 1000 % 86400);
  p[8] = (uint8_t)(seconds / 3600);
  p[9] = (uint8_t)(seconds / 60 % 60);
  p[10] = (uint8_t)(seconds % 60);
  put_le32(p + 12, (uint32_t)((uint64_t)utc % 1000 * 1000000));
  put_le16(p + 16, (uint16_t)(accuracy / 1000000000));
  put_le32(p + 20, (uint32_t)(accuracy % 1000000000));
  uint8_t a = 0, b = 0;
  for (size_t i = 2; i < 30; ++i) { a = (uint8_t)(a + t->initial[i]); b = (uint8_t)(b + a); }
  t->initial[30] = a; t->initial[31] = b;
  return RESULT_OK;
}

static uint64_t wire_us(size_t bytes)
{
  /* Every caller's accepted count/frame is bounded by the validated 84 B max. */
  return ceil_div((uint64_t)bytes * UINT64_C(10000000), 115200);
}

static size_t frame_length(const struct transaction *t)
{
  return t->initial_frame ? sizeof t->initial : t->frame_end - t->frame_start;
}

static bool partial_frame(const struct transaction *t)
{
  return t->written != 0 && t->written < frame_length(t);
}

static bool select_next(struct transaction *t, const struct bench_case *c)
{
  size_t offset = t->initial_frame ? 0 : t->frame_end;
  while (offset < t->length) {
    const uint8_t *f = t->data + offset;
    size_t end = offset + ((size_t)f[4] | (size_t)f[5] << 8) + 8;
    if (f[3] != 0x40 && (c->product == 0 || f[3] != 0x20 ||
                         !memcmp(f + 10, t->date, 3))) {
      t->frame_start = offset;
      t->frame_end = end;
      t->initial_frame = false;
      t->written = 0;
      return true;
    }
    offset = end;
  }
  return false;
}

static int inject(struct transaction *t, const struct bench_case *c,
                  struct bench_report *report)
{
  for (;;) {
    uint64_t now = bench_step();
    if (c->cancel_after_tx != UINT32_MAX && t->total_written >= c->cancel_after_tx)
      return RESULT_CANCELLED;
    if (now >= t->frame_deadline) return RESULT_TIMEOUT;
    if (now < t->wait_until) continue;
    size_t length = frame_length(t);
    uint64_t transport = 0;
    if (t->written == 0) {
      uint64_t backlog = t->queued_until > now ? t->queued_until - now : 0;
      if (!add_u64(t->frame_deadline - now, backlog, &transport) ||
          !add_u64(transport, wire_us(length), &transport)) return RESULT_INVALID;
      if (c->product == 1) {
        uint8_t date[3];
        int result = current_day(&t->time, now, transport, date);
        if (result != RESULT_OK) return result;
        if (memcmp(t->date, date, 3)) return RESULT_EXPIRED;
      }
      if (t->initial_frame) {
        int result = make_initial(t, now, transport);
        if (result != RESULT_OK) return result;
      }
    }
    const uint8_t *frame = t->initial_frame ? t->initial : t->data + t->frame_start;
    ssize_t n = bench_uart_write(frame + t->written, length - t->written);
    if (n < 0) {
      if (retry_io(bench_errno())) continue;
      return RESULT_IO;
    }
    if (n == 0 || (size_t)n > length - t->written) return RESULT_IO;
    if (t->initial_frame && t->written == 0) {
      report->initial_at_us = now;
      report->initial_transport_us = transport;
    }
    t->written += (size_t)n;
    t->total_written += (size_t)n;
    uint64_t queued = t->queued_until > now ? t->queued_until : now;
    if (!add_u64(queued, wire_us((size_t)n), &t->queued_until)) return RESULT_INVALID;
    if (t->written < length) continue;
    if (!select_next(t, c)) return RESULT_OK;
    if (!add_u64(t->queued_until, 20000, &t->wait_until) ||
        !add_u64(t->wait_until, FRAME_US, &t->frame_deadline)) return RESULT_INVALID;
    if (t->frame_deadline > t->deadline) t->frame_deadline = t->deadline;
  }
}

int aiding_run(const struct bench_case *c, struct bench_report *report)
{
  if (!c || !report) return -1;
  memset(report, 0, sizeof *report);
  struct transaction t = {0};
  report->state_bytes = (uint32_t)sizeof t;
  int result = validate_request(c);
  if (result != RESULT_OK) goto done;
  if (c->acquisition > ACQUIRE_CACHE || c->cache_fault > CACHE_FAIL_RENAME ||
      (c->acquisition != ACQUIRE_DOWNLOAD && (!c->cache_path || !c->temporary_path))) {
    result = RESULT_INVALID;
    goto done;
  }
  if (c->acquisition == ACQUIRE_CACHE) {
    (void)bench_step();
    result = load_cache(&t, c);
    t.time.utc_ms = c->fresh_utc_ms;
    t.time.observed_us = c->fresh_observed_us;
    t.time.error_ns = (uint64_t)c->fresh_error_ms * UINT64_C(1000000);
    report->received_us = c->fresh_observed_us;
    bench_observe();
  } else {
    result = download(&t, c, report);
    if (result == RESULT_OK && c->acquisition == ACQUIRE_SAVE) {
      report->cache_saved = save_cache(&t, c) == RESULT_OK;
      bench_observe();
    }
  }
  if (result != RESULT_OK) goto done;
  for (uint32_t busy = 0; ; ++busy) {
    uint64_t now = bench_step();
    if (busy < c->busy_polls) continue;
    if (memcmp(c->format, "MGA1", 4)) { result = RESULT_UNSUPPORTED; goto done; }
    if (c->product == 1) {
      result = current_day(&t.time, now, 0, t.date);
      if (result != RESULT_OK) goto done;
    }
    result = validate_payload(&t, c);
    if (result != RESULT_OK) goto done;
    result = make_initial(&t, now, 0);
    if (result != RESULT_OK) goto done;
    if (!add_u64(now, TRANSACTION_US, &t.deadline) ||
        !add_u64(now, FRAME_US, &t.frame_deadline)) { result = RESULT_INVALID; goto done; }
    t.initial_frame = true;
    break;
  }
  result = inject(&t, c, report);
  if ((result == RESULT_CANCELLED || result == RESULT_TIMEOUT || result == RESULT_IO) &&
      partial_frame(&t)) report->quarantined = 1;
done:
  release_payload(&t);
  report->result = (uint32_t)result;
  bench_observe();
  return 0;
}
