/* SPDX-License-Identifier: MIT */
/* Qualification-only virtual V4L2 camera. Fixed startup cache, existing work queue. */
#include <nuttx/config.h>
#include <nuttx/cache.h>
#include <nuttx/clock.h>
#include <nuttx/fs/fs.h>
#include <nuttx/mutex.h>
#include <nuttx/signal.h>
#include <nuttx/wqueue.h>
#include <sys/videoio.h>
#include <errno.h>
#include <inttypes.h>
#include <malloc.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include "arch/xtensa/src/esp32s3/esp32s3_spiflash.h"
#include "arch/xtensa/src/esp32s3/esp32s3_dma.h"

#define WIDTH 320u
#define HEIGHT 240u
#define FPS 17u
#define FRAME_BYTES (WIDTH * HEIGHT * 2u)
#define FLASH_OFFSET 0x500000u
#define FLASH_LIMIT 0xf00000u
#define FLASH_PAGE_BYTES 65536u
#define MAX_FRAMES 68u
#define CACHE_LIMIT (5u * 1024u * 1024u)
#define BUFFER_COUNT 3u
#define COPY_NODE_BYTES 4032u
#define COPY_NODES ((FRAME_BYTES + COPY_NODE_BYTES - 1) / COPY_NODE_BYTES)
#define COPY_TIMEOUT_US 25000u

struct clip_header
{
  char magic[8];
  uint32_t width, height, fps, frames, unique_frames, data_offset;
};

enum buffer_state { EMPTY, QUEUED, FILLING, READY, HELD };

struct replay_buffer
{
  uintptr_t address;
  enum buffer_state state;
  uint64_t sequence, stamp;
};

static uint32_t frame_count;
static uint8_t frame_indices[MAX_FRAMES];
static uint8_t *cache;
static uint32_t cache_heap_bytes;
static mutex_t lock = NXMUTEX_INITIALIZER;
static bool opened, configured, streaming;
static struct replay_buffer buffers[BUFFER_COUNT];
static struct work_s work;
static struct esp32s3_dmadesc_s tx[COPY_NODES] __attribute__((aligned(4)));
static struct esp32s3_dmadesc_s rx[COPY_NODES] __attribute__((aligned(4)));
static int dma_channel = -1;
static int fault;
static uint64_t epoch_us, next_sequence, delivered, skipped;
static uint64_t measure_at, max_copy_us, total_copy_us;

void __real_board_late_initialize(void);
int nxrs_stream_metrics_cores(uint32_t values[6], uint64_t times[3], uint64_t cores[3]);
static int load_clip(void);

static uint64_t monotonic_us(void)
{
  struct timespec stamp;
  clock_gettime(CLOCK_MONOTONIC, &stamp);
  return (uint64_t)stamp.tv_sec * 1000000u + stamp.tv_nsec / 1000u;
}

static void metrics(uint64_t now)
{
  uint32_t heap[6];
  uint64_t times[3], cores[3];
  if (nxrs_stream_metrics_cores(heap, times, cores) == 0)
    {
      printf("PIL_METRICS epoch_us=%" PRIu64 " wall_us=%" PRIu64 " idle0_us=%" PRIu64
             " idle1_us=%" PRIu64 " user_used=%" PRIu32 " kernel_used=%" PRIu32
             " user_free=%" PRIu32 " user_largest=%" PRIu32
             " kernel_free=%" PRIu32 " kernel_largest=%" PRIu32
             " delivered=%" PRIu64 " skipped=%" PRIu64 " max_copy_us=%" PRIu64
             " total_copy_us=%" PRIu64 " cache_heap_bytes=%" PRIu32 "\n",
             epoch_us, times[0], cores[1], cores[2], heap[0], heap[1], heap[2], heap[3],
             heap[4], heap[5], delivered, skipped, max_copy_us, total_copy_us, cache_heap_bytes);
    }
  measure_at = now + 5000000u;
  max_copy_us = 0;
}

static void reset_buffers(void)
{
  memset(buffers, 0, sizeof(buffers));
  streaming = false;
  fault = 0;
}

static bool dma_parked(void)
{
  return esp32s3_dma_is_idle(dma_channel, true) && esp32s3_dma_is_idle(dma_channel, false);
}

static int wait_dma(void)
{
  uint64_t deadline = monotonic_us() + COPY_TIMEOUT_US;
  while (!dma_parked())
    {
      if (monotonic_us() >= deadline) return -ETIMEDOUT;
      nxsig_usleep(1000);
    }
  return OK;
}

static int stop_dma(void)
{
  if (dma_channel < 0) return OK;
  esp32s3_dma_disable(dma_channel, true);
  esp32s3_dma_disable(dma_channel, false);
  if (wait_dma() < 0) return -EBUSY;
  esp32s3_dma_reset_channel(dma_channel, true);
  esp32s3_dma_reset_channel(dma_channel, false);
  if (!dma_parked()) return -EBUSY;
  esp32s3_dma_release(dma_channel);
  dma_channel = -1;
  return OK;
}

static int stop_stream(void)
{
  int ret = nxmutex_lock(&lock);
  if (ret < 0) return ret;
  streaming = false;
  nxmutex_unlock(&lock);
  ret = work_cancel_sync(LPWORK, &work);
  if (ret < 0 && ret != -ENOENT) return ret;
  ret = stop_dma();
  if (ret < 0) return ret;
  ret = nxmutex_lock(&lock);
  if (ret < 0) return ret;
  reset_buffers();
  nxmutex_unlock(&lock);
  return OK;
}

static int replay_open(struct file *file)
{
  int ret = nxmutex_lock(&lock);
  if (ret < 0) return ret;
  if (opened) ret = -EBUSY;
  else
    {
      opened = true;
      configured = false;
      reset_buffers();
    }
  nxmutex_unlock(&lock);
  return ret;
}

static int replay_close(struct file *file)
{
  int ret = stop_stream();
  if (ret < 0) return ret;
  ret = nxmutex_lock(&lock);
  if (ret < 0) return ret;
  opened = false;
  configured = false;
  nxmutex_unlock(&lock);
  return OK;
}

/* A narrow grayscale marker carries the actual replay sequence through both
 * codecs, allowing the receiver to identify the image after decoding. */
static void mark(uint8_t *frame, uint32_t sequence)
{
  unsigned parity = 0;
  for (unsigned cell = 0; cell < 27; ++cell)
    {
      unsigned bit = cell == 0 ? 1 : cell == 1 ? 0 :
                     cell == 26 ? parity : (sequence >> (cell - 2)) & 1u;
      if (cell >= 2 && cell < 26) parity ^= bit;
      for (unsigned y = 0; y < 8; ++y)
        {
          uint8_t *pixel = frame + (y * WIDTH + cell * 8) * 2;
          for (unsigned x = 0; x < 8; ++x)
            {
              *pixel++ = bit ? 235 : 16;
              *pixel++ = 128;
            }
        }
    }
}

static int copy_frame(uint8_t *destination, uint64_t sequence)
{
  const uint8_t *source = cache + frame_indices[sequence % frame_count] * FRAME_BYTES;
  if ((uintptr_t)destination % 64 || dma_channel < 0) return -EINVAL;
  up_flush_dcache((uintptr_t)destination, (uintptr_t)destination + FRAME_BYTES);
  /* Both chains use 64-byte-aligned external RAM nodes. The generic TX
   * descriptor helper does not round its external-memory node length. */
  size_t offset = 0;
  for (unsigned i = 0; i < COPY_NODES; ++i)
    {
      size_t length = FRAME_BYTES - offset;
      if (length > COPY_NODE_BYTES) length = COPY_NODE_BYTES;
      bool last = i + 1 == COPY_NODES;
      tx[i].ctrl = ESP32S3_DMA_CTRL_OWN | length |
                   (length << ESP32S3_DMA_CTRL_DATALEN_S) | (last ? ESP32S3_DMA_CTRL_EOF : 0);
      tx[i].pbuf = source + offset;
      tx[i].next = last ? NULL : &tx[i + 1];
      rx[i].ctrl = ESP32S3_DMA_CTRL_OWN | length;
      rx[i].pbuf = destination + offset;
      rx[i].next = last ? NULL : &rx[i + 1];
      offset += length;
    }
  esp32s3_dma_load(tx, dma_channel, true);
  esp32s3_dma_load(rx, dma_channel, false);
  esp32s3_dma_clear_interrupt(dma_channel, false, UINT32_MAX);
  esp32s3_dma_enable(dma_channel, false);
  esp32s3_dma_enable(dma_channel, true);
  uint64_t deadline = monotonic_us() + COPY_TIMEOUT_US;
  while ((*(volatile uint32_t *)&rx[COPY_NODES - 1].ctrl & ESP32S3_DMA_CTRL_OWN) || !dma_parked())
    {
      if (monotonic_us() >= deadline) return -ETIMEDOUT;
      nxsig_usleep(1000);
    }
  size_t received = 0;
  for (unsigned i = 0; i < COPY_NODES; ++i)
    {
      uint32_t ctrl = *(volatile uint32_t *)&rx[i].ctrl;
      if (ctrl & (ESP32S3_DMA_CTRL_OWN | ESP32S3_DMA_CTRL_ERREOF)) return -EIO;
      received += (ctrl >> ESP32S3_DMA_CTRL_DATALEN_S) & ESP32S3_DMA_CTRL_DATALEN_V;
    }
  if (received != FRAME_BYTES) return -EIO;
  up_invalidate_dcache((uintptr_t)destination, (uintptr_t)destination + FRAME_BYTES);
  mark(destination, (uint32_t)sequence);
  return OK;
}

static int oldest_ready(void)
{
  int index = -1;
  for (unsigned i = 0; i < BUFFER_COUNT; ++i)
    if (buffers[i].state == READY && (index < 0 || buffers[i].sequence < buffers[index].sequence))
      index = i;
  return index;
}

static void capture_work(void *arg);

static int schedule_next(void)
{
  uint64_t due = epoch_us + (next_sequence * 1000000u + FPS - 1) / FPS;
  uint64_t now = monotonic_us();
  clock_t ticks = due > now ? USEC2TICK(due - now) : 1;
  return work_queue(LPWORK, &work, capture_work, NULL, ticks);
}

static void capture_work(void *arg)
{
  nxmutex_lock(&lock);
  if (!streaming) goto done;
  uint64_t now = monotonic_us();
  if (now < epoch_us) goto schedule;
  uint64_t sequence = (now - epoch_us) * FPS / 1000000u;
  if (sequence < next_sequence) goto schedule;
  skipped += sequence - next_sequence;
  next_sequence = sequence + 1;
  int index = -1;
  for (unsigned i = 0; i < BUFFER_COUNT; ++i)
    if (buffers[i].state == QUEUED) { index = i; break; }
  if (index < 0)
    {
      index = oldest_ready();
      skipped++;
      if (index < 0) goto schedule;
    }
  struct replay_buffer *slot = &buffers[index];
  slot->state = FILLING;
  nxmutex_unlock(&lock);
  uint64_t copy_start = monotonic_us();
  int ret = copy_frame((void *)slot->address, sequence);
  uint64_t copy_us = monotonic_us() - copy_start;
  nxmutex_lock(&lock);
  if (!streaming) goto done;
  if (ret < 0)
    {
      fault = ret;
      goto done;
    }
  slot->sequence = sequence;
  slot->stamp = epoch_us + sequence * 1000000u / FPS;
  slot->state = READY;
  delivered++;
  total_copy_us += copy_us;
  if (copy_us > max_copy_us) max_copy_us = copy_us;
  if (now >= measure_at)
    {
      nxmutex_unlock(&lock);
      metrics(now);
      nxmutex_lock(&lock);
      if (!streaming) goto done;
    }
schedule:
  fault = schedule_next();
done:
  nxmutex_unlock(&lock);
}

static int dequeue(struct v4l2_buffer *buffer)
{
  if (!streaming) return -EINVAL;
  if (fault < 0) return fault;
  int index = oldest_ready();
  if (index < 0) return -EAGAIN;
  struct replay_buffer *slot = &buffers[index];
  buffer->index = index;
  buffer->m.userptr = slot->address;
  buffer->memory = V4L2_MEMORY_USERPTR;
  buffer->length = FRAME_BYTES;
  buffer->bytesused = FRAME_BYTES;
  buffer->flags = V4L2_BUF_FLAG_TIMESTAMP_MONOTONIC;
  buffer->sequence = (uint32_t)slot->sequence;
  buffer->timestamp.tv_sec = slot->stamp / 1000000u;
  buffer->timestamp.tv_usec = slot->stamp % 1000000u;
  slot->state = HELD;
  return OK;
}

static int replay_ioctl_locked(int command, unsigned long arg)
{
  switch (command)
    {
      case VIDIOC_S_FMT:
        {
          struct v4l2_format *format = (void *)arg;
          if (streaming || format->type != V4L2_BUF_TYPE_VIDEO_CAPTURE ||
              format->fmt.pix.width != WIDTH || format->fmt.pix.height != HEIGHT ||
              format->fmt.pix.pixelformat != V4L2_PIX_FMT_YUYV) return -EINVAL;
          configured = true;
          return OK;
        }
      case VIDIOC_REQBUFS:
        {
          struct v4l2_requestbuffers *request = (void *)arg;
          if (!configured || streaming || request->count != BUFFER_COUNT ||
              request->memory != V4L2_MEMORY_USERPTR ||
              request->mode != V4L2_BUF_MODE_RING) return -EINVAL;
          reset_buffers();
          return OK;
        }
      case VIDIOC_QBUF:
        {
          struct v4l2_buffer *buffer = (void *)arg;
          if (!configured || buffer->index >= BUFFER_COUNT ||
              buffer->memory != V4L2_MEMORY_USERPTR || !buffer->m.userptr ||
              buffer->length != FRAME_BYTES) return -EINVAL;
          struct replay_buffer *slot = &buffers[buffer->index];
          if ((slot->state != EMPTY && slot->state != HELD) ||
              (slot->address && slot->address != buffer->m.userptr))
            return -EINVAL;
          slot->address = buffer->m.userptr;
          slot->state = QUEUED;
          return OK;
        }
      case VIDIOC_STREAMON:
        if (!configured || streaming) return -EINVAL;
        for (unsigned i = 0; i < BUFFER_COUNT; ++i)
          if (buffers[i].state != QUEUED) return -EINVAL;
        dma_channel = esp32s3_dma_request(ESP32S3_DMA_PERIPH_MEM, 1, 1, true);
        if (dma_channel < 0) return -ENOMEM;
        esp32s3_dma_set_ext_memblk(dma_channel, true, ESP32S3_DMA_EXT_MEMBLK_64B);
        esp32s3_dma_set_ext_memblk(dma_channel, false, ESP32S3_DMA_EXT_MEMBLK_64B);
        epoch_us = monotonic_us() + 1000000u / FPS;
        next_sequence = delivered = skipped = max_copy_us = total_copy_us = 0;
        streaming = true;
        measure_at = epoch_us + 5000000u;
        printf("PIL_BEGIN epoch_us=%" PRIu64 " frames=%" PRIu32 " fps=%u\n",
               epoch_us, frame_count, FPS);
        fault = schedule_next();
        return fault;
      case VIDIOC_DQBUF:
        return dequeue((void *)arg);
      default:
        return -ENOTTY;
    }
}

static int replay_ioctl(struct file *file, int command, unsigned long arg)
{
  if (!arg) return -EINVAL;
  if (command == VIDIOC_STREAMOFF) return stop_stream();
  int ret = nxmutex_lock(&lock);
  if (ret < 0) return ret;
  ret = replay_ioctl_locked(command, arg);
  nxmutex_unlock(&lock);
  return ret;
}

static const struct file_operations ops = {
  .open = replay_open,
  .close = replay_close,
  .ioctl = replay_ioctl,
};

static int load_clip(void)
{
  /* The native mapper finds the first free MMU entry. Load and retire one
   * page at a time so a fragmented address map cannot be overwritten. */
  struct clip_header header;
  struct spiflash_map_req_s mapping = { .src_addr = FLASH_OFFSET, .size = FLASH_PAGE_BYTES };
  int ret = esp32s3_mmap(&mapping);
  if (ret < 0) return ret;
  memcpy(&header, mapping.ptr, sizeof(header));
  if (memcmp(header.magic, "NXRSCAM2", 8) || header.width != WIDTH ||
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
  up_flush_dcache((uintptr_t)cache, (uintptr_t)cache + bytes);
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
  printf("PIL_LOAD status=%d frames=%" PRIu32 " cache_heap_bytes=%" PRIu32 "\n", ret, frame_count, cache_heap_bytes);
  if (ret >= 0) ret = register_driver("/dev/video-pil", &ops, 0660, NULL);
  if (ret < 0 && cache != NULL)
    {
      free(cache);
      cache = NULL;
      frame_count = 0;
    }
  printf("PIL_REGISTER status=%d\n", ret);
}
