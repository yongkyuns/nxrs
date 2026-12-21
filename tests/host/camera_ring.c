/* Exercise the actual native ring operations with three caller-owned buffers. */
#include <assert.h>
#include <stdbool.h>
#include <stddef.h>

typedef unsigned irqstate_t;
enum { V4L2_BUF_MODE_RING, V4L2_BUF_MODE_FIFO };
typedef struct buffer {
  struct buffer *next;
} vbuf_container_t;

typedef struct {
  vbuf_container_t *vbuf_top, *vbuf_tail, *vbuf_next;
  int mode, lock_queue;
} video_framebuff_t;

static irqstate_t spin_lock_irqsave(int *lock) { (void)lock; return 0; }
static void spin_unlock_irqrestore(int *lock, irqstate_t flags)
{ (void)lock; (void)flags; }

#include "camera_ring.inc"

int main(void)
{
  vbuf_container_t a = {0}, b = {0}, c = {0};
  video_framebuff_t ring = {.mode=V4L2_BUF_MODE_RING};
  video_framebuff_queue_container(&ring, &a);
  video_framebuff_queue_container(&ring, &b);
  video_framebuff_queue_container(&ring, &c);
  assert(ring.vbuf_next == &a);
  video_framebuff_capture_done(&ring);
  assert(video_framebuff_dq_valid_container(&ring) == &a);
  assert(ring.vbuf_next == &b && a.next == NULL);

  /* B and C keep capturing while the consumer encodes A. Every wrap
   * retains the most recent completed buffer and the current DMA owner. */
  for (int i = 0; i < 101; ++i)
    {
      assert(ring.vbuf_next != &a);
      video_framebuff_capture_done(&ring);
    }

  vbuf_container_t *latest = video_framebuff_dq_valid_container(&ring);
  assert(latest == &b && ring.vbuf_next == &c && latest->next == NULL);
  assert(video_framebuff_dq_valid_container(&ring) == NULL);
  video_framebuff_queue_container(&ring, &a);
  video_framebuff_queue_container(&ring, latest);
  video_framebuff_capture_done(&ring);
  assert(video_framebuff_dq_valid_container(&ring) == &c);
  assert(ring.vbuf_next == &a);
  return 0;
}
