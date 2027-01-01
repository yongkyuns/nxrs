/* SPDX-License-Identifier: MIT */
/* Target-only flash loading and native resource measurements. The Rust camera
 * owns the replay timeline and lends immutable frames directly to the codec. */
#include <nuttx/config.h>
#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdbool.h>
#include <unistd.h>
#include <inttypes.h>
#include <malloc.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#ifndef CONFIG_ARCH_CHIP_RP23XX
#include "arch/xtensa/src/esp32s3/esp32s3_spiflash.h"
#endif

#define WIDTH 320u
#define HEIGHT 240u
#define FPS 17u
#define FRAME_BYTES (WIDTH * HEIGHT * 2u)
#define FLASH_OFFSET 0x500000u
#define FLASH_LIMIT 0xf00000u
#define FLASH_PAGE_BYTES 65536u
#define MAX_FRAMES 68u
#define CACHE_LIMIT (5u * 1024u * 1024u)

struct clip_header
{
  char magic[8];
  uint32_t width, height, fps, frames, unique_frames, data_offset;
};

static uint32_t frame_count, unique_count;
static uint8_t frame_indices[MAX_FRAMES];
static const uint8_t *cache;
static uint32_t clip_width, clip_height;
static uint32_t cache_heap_bytes;
static int clip_result = -EINPROGRESS;
static int report_fd = -1;
static bool report_partial;

/* The fixture runs with an unattended USB console during network FOTA.
 * Ordinary blocking stdio can fill the native UART ring and stall startup or
 * camera acquisition. Keep one task-context diagnostic descriptor, limit a
 * record to 20 ms, and preserve line framing after a short write.
 */
static uint64_t report_ms(void)
{
  struct timespec now;
  if (clock_gettime(CLOCK_MONOTONIC, &now) < 0) return UINT64_MAX;
  return (uint64_t)now.tv_sec * 1000u + now.tv_nsec / 1000000u;
}

static void pil_report(const char *format, ...)
{
  char line[640];
  va_list args;
  if (report_fd < 0)
    {
      report_fd = open("/dev/console", O_WRONLY | O_NONBLOCK);
      if (report_fd < 0) return;
    }

  va_start(args, format);
  int length = vsnprintf(line, sizeof(line), format, args);
  va_end(args);
  if (length <= 0 || (size_t)length >= sizeof(line)) return;

  /* A previous incomplete line can never be concatenated with a new
   * measurement.  Its reader will discard an incomplete measurement.
   */
  if (report_partial)
    {
      if (write(report_fd, "\n", 1) != 1) return;
      report_partial = false;
    }

  size_t sent = 0;
  uint64_t started = report_ms();
  if (started == UINT64_MAX) return;
  uint64_t deadline = started + 20;
  do
    {
      ssize_t count = write(report_fd, line + sent, (size_t)length - sent);
      if (count > 0)
        {
          sent += count;
        }
      else if (count < 0 && errno != EAGAIN && errno != EWOULDBLOCK &&
               errno != EBUSY && errno != EINTR)
        {
          break;
        }
      else
        {
          /* The console's native nonblocking write uses try-lock admission.
           * Poll registration can block behind an ordinary console writer.
           */
          usleep(1000);
        }
    }
  while (sent < (size_t)length && report_ms() < deadline);

  report_partial = sent != 0 && sent < (size_t)length;
}


static int load_clip(void);
#ifndef CONFIG_ARCH_CHIP_RP23XX
void __real_board_late_initialize(void);
#endif
int nxrs_stream_metrics_cores(uint32_t values[6], uint64_t times[3], uint64_t cores[3]);
#ifdef CONFIG_SYSTEM_STACKMONITOR
int stackmonitor_start_main(int argc, char **argv);
#endif

int pil_clip(const uint8_t **frames, const uint8_t **indices,
             uint32_t *count, uint32_t *unique, uint32_t width, uint32_t height)
{
#ifdef CONFIG_ARCH_CHIP_RP23XX
  if (cache == NULL)
    {
      clip_result = load_clip();
    }
#endif
  /* Board initialization may run before task-context console writes are
   * safe. Report its result only when the application opens the source.
   */
  pil_report("PIL_LOAD status=%d frames=%" PRIu32 " cache_heap_bytes=%" PRIu32 "\n",
             clip_result, frame_count, cache_heap_bytes);
  if (clip_result < 0) return clip_result;
  if (width != clip_width || height != clip_height) return -EINVAL;
  if (cache == NULL || !frame_count) return -EIO;
  *frames = cache;
  *indices = frame_indices;
  *count = frame_count;
  *unique = unique_count;
  return OK;
}

uint64_t pil_epoch(uint64_t epoch_ms)
{
#ifdef CONFIG_SYSTEM_STACKMONITOR
  /* This fixture may enable the native diagnostic monitor. */
  stackmonitor_start_main(0, NULL);
#endif
  struct timespec stamp;
  clock_gettime(CLOCK_MONOTONIC, &stamp);
  uint64_t epoch_us = (uint64_t)stamp.tv_sec * 1000000u + stamp.tv_nsec / 1000u;
  pil_report("PIL_BEGIN epoch_us=%" PRIu64 " epoch_ms=%" PRIu64 " frames=%" PRIu32 " fps=%u\n",
         epoch_us, epoch_ms, frame_count, FPS);
  return epoch_us;
}

void pil_metrics(uint64_t epoch_us, uint64_t epoch_ms, uint64_t scheduled,
                 uint64_t skipped, uint64_t borrowed)
{
  uint32_t heap[6];
  uint64_t times[3], cores[3];
  if (nxrs_stream_metrics_cores(heap, times, cores) == 0)
    {
      pil_report("PIL_METRICS epoch_us=%" PRIu64 " epoch_ms=%" PRIu64
             " wall_us=%" PRIu64 " cpu_count=%" PRIu64 " idle0_us=%" PRIu64 " idle1_us=%" PRIu64
             " user_used=%" PRIu32 " kernel_used=%" PRIu32
             " user_free=%" PRIu32 " user_largest=%" PRIu32
             " kernel_free=%" PRIu32 " kernel_largest=%" PRIu32
             " delivered=%" PRIu64 " skipped=%" PRIu64 " borrowed=%" PRIu64
             " max_copy_us=0 total_copy_us=0 cache_heap_bytes=%" PRIu32 "\n",
             epoch_us, epoch_ms, times[0], cores[0], cores[1], cores[2], heap[0], heap[1], heap[2], heap[3],
             heap[4], heap[5], scheduled, skipped, borrowed, cache_heap_bytes);
    }
}

#ifdef CONFIG_ARCH_CHIP_RP23XX
/* Reserve 0x200000..0x3effff in the qualification flash image. Settings
 * occupy the final 64 KiB. The host verifies image and recording extents.
 * XIP is read-only while replaying; NuttX owns safe flash maintenance. */
static int load_clip(void)
{
  const uint8_t *base = (const uint8_t *)(0x10000000u + 0x200000u);
  struct clip_header header;
  memcpy(&header, base, sizeof(header));
  if (memcmp(header.magic, "NXRSCAM3", 8) || !header.width || header.width > 640 ||
      (header.width & 1) || !header.height || header.height > 480 ||
      header.fps != FPS || !header.frames || header.frames > MAX_FRAMES ||
      !header.unique_frames || header.unique_frames > MAX_FRAMES ||
      header.data_offset < sizeof(header) + header.frames || header.data_offset >= FLASH_PAGE_BYTES)
    return -EINVAL;
  size_t bytes = (size_t)header.width * header.height * 2 * header.unique_frames;
  if (bytes > 0x1f0000u - header.data_offset) return -EINVAL;
  memcpy(frame_indices, base + sizeof(header), header.frames);
  for (unsigned i = 0; i < header.frames; ++i)
    if (frame_indices[i] >= header.unique_frames) return -EINVAL;
  cache = base + header.data_offset;
  frame_count = header.frames;
  unique_count = header.unique_frames;
  clip_width = header.width;
  clip_height = header.height;
  return OK;
}
#else
static int load_clip(void)
{
  /* The native mapper finds the first free MMU entry. Load and retire one
   * page at a time so a fragmented address map cannot be overwritten. */
  struct clip_header header;
  struct spiflash_map_req_s mapping = { .src_addr = FLASH_OFFSET, .size = FLASH_PAGE_BYTES };
  int ret = esp32s3_mmap(&mapping);
  if (ret < 0) return ret;
  memcpy(&header, mapping.ptr, sizeof(header));
  if (memcmp(header.magic, "NXRSCAM3", 8) || header.width != WIDTH ||
      header.height != HEIGHT || header.fps != FPS || header.frames == 0 || header.frames > MAX_FRAMES ||
      header.unique_frames == 0 || header.unique_frames > CACHE_LIMIT / FRAME_BYTES ||
      header.data_offset < sizeof(header) + header.frames || header.data_offset >= FLASH_PAGE_BYTES)
    {
      esp32s3_ummap(&mapping);
      return -EINVAL;
    }
  memcpy(frame_indices, (const uint8_t *)mapping.ptr + sizeof(header), header.frames);
  esp32s3_ummap(&mapping);
  for (unsigned i = 0; i < header.frames; ++i)
    if (frame_indices[i] >= header.unique_frames) return -EINVAL;
  size_t bytes = header.unique_frames * FRAME_BYTES;
  if (header.data_offset + bytes > FLASH_LIMIT - FLASH_OFFSET) return -EINVAL;
  struct mallinfo before = mallinfo();
  cache = memalign(64, bytes);
  if (cache == NULL) return -ENOMEM;
  /* ESP32-S3 SOC_EXTRAM_DATA_LOW/HIGH, matching the native camera fixture. */
  if ((uintptr_t)cache < 0x3c000000u || (uintptr_t)cache + bytes > 0x3e000000u)
    { ret = -ENOMEM; goto error; }
  struct mallinfo after = mallinfo();
  cache_heap_bytes = before.fordblks - after.fordblks;
  size_t offset = header.data_offset;
  uint8_t *destination = (uint8_t *)cache;
  size_t remaining = bytes;
  while (remaining != 0)
    {
      size_t in_page = offset % FLASH_PAGE_BYTES;
      size_t length = FLASH_PAGE_BYTES - in_page;
      if (length > remaining) length = remaining;
      mapping.src_addr = FLASH_OFFSET + offset - in_page;
      ret = esp32s3_mmap(&mapping);
      if (ret < 0) goto error;
      memcpy(destination, (const uint8_t *)mapping.ptr + in_page, length);
      esp32s3_ummap(&mapping);
      offset += length;
      destination += length;
      remaining -= length;
    }
  frame_count = header.frames;
  unique_count = header.unique_frames;
  clip_width = header.width;
  clip_height = header.height;
  return OK;
error:
  free((void *)cache);
  cache = NULL;
  cache_heap_bytes = 0;
  return ret;
}

#endif

#ifndef CONFIG_ARCH_CHIP_RP23XX
void __wrap_board_late_initialize(void)
{
  __real_board_late_initialize();
  clip_result = load_clip();
}
#endif
