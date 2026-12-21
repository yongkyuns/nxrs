/* SPDX-License-Identifier: MIT */
/* Target-only flash loading and native resource measurements. The Rust camera
 * owns the replay timeline and lends immutable frames directly to the codec. */
#include <nuttx/config.h>
#include <errno.h>
#include <inttypes.h>
#include <malloc.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include "arch/xtensa/src/esp32s3/esp32s3_spiflash.h"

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
static uint8_t *cache;
static uint32_t cache_heap_bytes;

void __real_board_late_initialize(void);
int nxrs_stream_metrics_cores(uint32_t values[6], uint64_t times[3], uint64_t cores[3]);

int pil_clip(const uint8_t **frames, const uint8_t **indices,
             uint32_t *count, uint32_t *unique)
{
  if (cache == NULL || !frame_count) return -EIO;
  *frames = cache;
  *indices = frame_indices;
  *count = frame_count;
  *unique = unique_count;
  return OK;
}

uint64_t pil_epoch(uint64_t epoch_ms)
{
  struct timespec stamp;
  clock_gettime(CLOCK_MONOTONIC, &stamp);
  uint64_t epoch_us = (uint64_t)stamp.tv_sec * 1000000u + stamp.tv_nsec / 1000u;
  printf("PIL_BEGIN epoch_us=%" PRIu64 " epoch_ms=%" PRIu64 " frames=%" PRIu32 " fps=%u\n",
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
      printf("PIL_METRICS epoch_us=%" PRIu64 " epoch_ms=%" PRIu64
             " wall_us=%" PRIu64 " idle0_us=%" PRIu64 " idle1_us=%" PRIu64
             " user_used=%" PRIu32 " kernel_used=%" PRIu32
             " user_free=%" PRIu32 " user_largest=%" PRIu32
             " kernel_free=%" PRIu32 " kernel_largest=%" PRIu32
             " delivered=%" PRIu64 " skipped=%" PRIu64 " borrowed=%" PRIu64
             " max_copy_us=0 total_copy_us=0 cache_heap_bytes=%" PRIu32 "\n",
             epoch_us, epoch_ms, times[0], cores[1], cores[2], heap[0], heap[1], heap[2], heap[3],
             heap[4], heap[5], scheduled, skipped, borrowed, cache_heap_bytes);
    }
}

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
  uint8_t *destination = cache;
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
  return OK;
error:
  free(cache);
  cache = NULL;
  cache_heap_bytes = 0;
  return ret;
}

void __wrap_board_late_initialize(void)
{
  __real_board_late_initialize();
  printf("PIL_LOAD begin\n");
  int ret = load_clip();
  printf("PIL_LOAD status=%d frames=%" PRIu32 " cache_heap_bytes=%" PRIu32 "\n",
         ret, frame_count, cache_heap_bytes);
}
