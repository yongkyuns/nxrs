/* SPDX-License-Identifier: MIT
 * Mechanical translations using the configured NuttX video ABI. Resource
 * ownership, allocation, validation and retry policy belong to Rust.
 */
#include <nuttx/config.h>
#include <nuttx/kmalloc.h>
#include <string.h>
#include <errno.h>
#include <fcntl.h>
#include <time.h>
#include <poll.h>
#include <sys/ioctl.h>
#include <sys/videoio.h>
#include "status.h"
#include "v4l2.h"

/* The profile selects internal DMA storage only on flat targets. The Rust
 * owner retains the allocation until native stream-off has acknowledged.
 */
uint8_t *camera_dma_alloc_internal(size_t length)
{
#if defined(CONFIG_BUILD_FLAT) && defined(CONFIG_MM_KERNEL_HEAP)
  uint8_t *buffer = kmm_memalign(64, length);
  if (buffer != NULL)
    {
      memset(buffer, 0, length);
    }
  return buffer;
#else
  return NULL;
#endif
}

void camera_dma_free_internal(uint8_t *buffer)
{
#if defined(CONFIG_BUILD_FLAT) && defined(CONFIG_MM_KERNEL_HEAP)
  kmm_free(buffer);
#else
  (void)buffer;
#endif
}

int camera_open_flags(void)
{
  return O_NONBLOCK;
}

int camera_format(int fd, uint16_t width, uint16_t height,
                       uint8_t pixels, uint32_t *actual_width,
                       uint32_t *actual_height, uint8_t *actual_pixels)
{
  struct v4l2_format format = {0};
  uint32_t expected;

  if (!actual_width || !actual_height || !actual_pixels) return -5;
  if (pixels == 1) expected = V4L2_PIX_FMT_RGB565;
  else if (pixels == 2) expected = V4L2_PIX_FMT_JPEG;
  else if (pixels == 3) expected = V4L2_PIX_FMT_RGB565X;
  else if (pixels == 4) expected = V4L2_PIX_FMT_YUYV;
  else return -1;

  format.type = V4L2_BUF_TYPE_VIDEO_CAPTURE;
  format.fmt.pix.width = width;
  format.fmt.pix.height = height;
  format.fmt.pix.pixelformat = expected;
  format.fmt.pix.field = V4L2_FIELD_NONE;
  if (ioctl(fd, VIDIOC_S_FMT, (unsigned long)(uintptr_t)&format) < 0)
    return rc_errno(errno);
  *actual_width = format.fmt.pix.width;
  *actual_height = format.fmt.pix.height;
  switch (format.fmt.pix.pixelformat)
    {
      case V4L2_PIX_FMT_RGB565: *actual_pixels = 1; break;
      case V4L2_PIX_FMT_JPEG: *actual_pixels = 2; break;
      case V4L2_PIX_FMT_RGB565X: *actual_pixels = 3; break;
      case V4L2_PIX_FMT_YUYV: *actual_pixels = 4; break;
      default: *actual_pixels = UINT8_MAX; break;
    }
  return 0;
}

int camera_quality(int fd, uint8_t quality)
{
  struct v4l2_control control = {0};
  if (quality < 1 || quality > 100) return -5;
  control.id = V4L2_CID_JPEG_COMPRESSION_QUALITY;
  control.value = quality;
  if (ioctl(fd, VIDIOC_S_CTRL, (unsigned long)(uintptr_t)&control) < 0)
    return rc_errno(errno);
  return 0;
}

int camera_buffers(int fd, uint32_t count, uint8_t ring)
{
  struct v4l2_requestbuffers request = {0};
  request.count = count;
  request.type = V4L2_BUF_TYPE_VIDEO_CAPTURE;
  request.memory = V4L2_MEMORY_USERPTR;
  request.mode = ring ? V4L2_BUF_MODE_RING : V4L2_BUF_MODE_FIFO;
  if (ioctl(fd, VIDIOC_REQBUFS, (unsigned long)(uintptr_t)&request) < 0)
    return rc_errno(errno);
  return request.count == count ? 0 : -5;
}

int camera_queue(int fd, uint32_t index, uint8_t *data, size_t length)
{
  struct v4l2_buffer buffer = {0};
  if (length > UINT32_MAX) return -5;
  buffer.index = index;
  buffer.type = V4L2_BUF_TYPE_VIDEO_CAPTURE;
  buffer.memory = V4L2_MEMORY_USERPTR;
  buffer.m.userptr = (unsigned long)(uintptr_t)data;
  buffer.length = (uint32_t)length;
  if (ioctl(fd, VIDIOC_QBUF, (unsigned long)(uintptr_t)&buffer) < 0)
    return rc_errno(errno);
  return 0;
}

int camera_dequeue(int fd, uint32_t *index, uintptr_t *address,
                        uint32_t *capacity, uint32_t *bytes, uint32_t *flags,
                        uint64_t *age_ms, uint64_t *capture_ms, uint32_t *sequence)
{
  struct v4l2_buffer buffer = {0};
  struct timespec now;
  if (!index || !address || !capacity || !bytes || !flags || !age_ms || !capture_ms || !sequence) return -5;
  if (clock_gettime(CLOCK_MONOTONIC, &now) < 0) return rc_errno(errno);
  buffer.type = V4L2_BUF_TYPE_VIDEO_CAPTURE;
  buffer.memory = V4L2_MEMORY_USERPTR;
  if (ioctl(fd, VIDIOC_DQBUF, (unsigned long)(uintptr_t)&buffer) < 0)
    return errno == EAGAIN || errno == EINTR ? 1 : rc_errno(errno);
  if (buffer.memory != V4L2_MEMORY_USERPTR) return -5;
  *sequence = buffer.sequence;
  *index = buffer.index;
  *address = (uintptr_t)buffer.m.userptr;
  *capacity = buffer.length;
  *bytes = buffer.bytesused;
  *flags = (buffer.flags & V4L2_BUF_FLAG_ERROR) != 0;
  *age_ms = 0;
  *capture_ms = UINT64_MAX;
  if ((buffer.flags & V4L2_BUF_FLAG_TIMESTAMP_MONOTONIC) != 0 &&
      buffer.timestamp.tv_sec >= 0 && buffer.timestamp.tv_usec >= 0 &&
      buffer.timestamp.tv_usec < 1000000)
    {
      uint64_t observed = (uint64_t)now.tv_sec * 1000 + now.tv_nsec / 1000000;
      uint64_t captured = (uint64_t)buffer.timestamp.tv_sec * 1000 +
                          buffer.timestamp.tv_usec / 1000;
      *age_ms = observed > captured ? observed - captured : 0;
      *capture_ms = captured;
    }
  return 0;
}

int camera_wait_ready(int fd, int timeout_ms)
{
  struct pollfd pfd = { .fd = fd, .events = POLLIN };
  int ret = poll(&pfd, 1, timeout_ms);
  if (ret < 0) return errno == EINTR ? 1 : rc_errno(errno);
  if (ret == 0) return -3;
  if (pfd.revents & (POLLERR | POLLHUP | POLLNVAL)) return -6;
  return (pfd.revents & POLLIN) ? 0 : 1;
}

int camera_stream(int fd, int on)
{
  enum v4l2_buf_type type = V4L2_BUF_TYPE_VIDEO_CAPTURE;
  if (ioctl(fd, on ? VIDIOC_STREAMON : VIDIOC_STREAMOFF,
            (unsigned long)(uintptr_t)&type) < 0)
    return rc_errno(errno);
  return 0;
}
