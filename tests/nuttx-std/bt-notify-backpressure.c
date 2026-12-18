/* SPDX-License-Identifier: MIT */
/* Drive the selected NuttX ATT send function with controlled resources. */
#include <assert.h>
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

#define FAR
#define CODE
#define MIN(a, b) ((a) < (b) ? (a) : (b))
#define BT_HOST2LE16(x) (x)
#define CONFIG_IOB_BUFSIZE 128
#define BLUETOOTH_MAX_FRAMELEN 128
#define BT_CONN_CONNECTED 1
#define BT_ACL_OUT 1
#define BT_ATT_OP_NOTIFY 0x1b
#define BT_L2CAP_CID_ATT 4

struct bt_att_hdr_s { uint8_t code; };
struct bt_att_notify_s { uint16_t handle; uint8_t value[]; } __attribute__((packed));
struct bt_l2cap_hdr_s { uint16_t len, cid; };
struct bt_hci_acl_hdr_s { uint16_t handle, len; };
struct bt_att_s { uint16_t mtu; };
struct bt_conn_s
{
  struct bt_att_s *att;
  unsigned state;
  uint16_t handle;
  int tx_queue;
  void (*notify_tx_ready)(uint16_t);
};
struct iob_s { size_t io_offset, io_len; };
struct bt_buf_s { size_t len; uint8_t bytes[CONFIG_IOB_BUFSIZE]; };
static struct bt_driver_s { unsigned head_reserve; } driver;
static struct { uint16_t le_mtu; struct bt_driver_s *btdev; }
  g_btdev = { .le_mtu = 27, .btdev = &driver };

static struct iob_s frame;
static struct bt_buf_s buffer;
static bool fail_frame, fail_buffer, frame_in_use, buffer_in_use;
static int queue_result;
static unsigned queued;

typedef int irqstate_t;
static irqstate_t enter_critical_section(void) { return 0; }
static void leave_critical_section(irqstate_t flags) { assert(flags == 0); }

static struct iob_s *iob_tryalloc(bool throttled)
{
  assert(throttled && !frame_in_use);
  frame_in_use = !fail_frame;
  return frame_in_use ? &frame : NULL;
}

static void iob_free(struct iob_s *iob)
{
  assert(iob == &frame && frame_in_use);
  frame_in_use = false;
}

static struct bt_buf_s *bt_buf_alloc(int type, struct iob_s *iob, size_t reserve)
{
  assert(type == BT_ACL_OUT && iob == &frame && frame_in_use && !buffer_in_use);
  assert(reserve == 0);
  buffer.len = 0;
  buffer_in_use = !fail_buffer;
  return buffer_in_use ? &buffer : NULL;
}

static void *bt_buf_extend(struct bt_buf_s *buf, size_t size)
{
  size_t offset = buf->len;
  buf->len += size;
  assert(buf->len <= sizeof(buf->bytes));
  return &buf->bytes[offset];
}

static int bt_queue_try_send(int *queue, struct bt_buf_s *buf)
{
  assert(queue && buf == &buffer && buffer_in_use);
  if (queue_result == 0)
    {
      ++queued;
    }
  return queue_result;
}

static void bt_buf_release(struct bt_buf_s *buf)
{
  assert(buf == &buffer && buffer_in_use);
  buffer_in_use = false;
  iob_free(&frame);
}

#include "bt-notify-functions.h"

static void ready(uint16_t handle)
{
  assert(handle == 1);
}

int main(void)
{
  struct bt_att_s att = { .mtu = 23 };
  struct bt_conn_s conn = { .att = &att, .state = BT_CONN_CONNECTED, .handle = 1 };
  const uint8_t value[] = {1, 2, 3};
  const uint8_t packet[] = {1, 0, 10, 0, 6, 0, 4, 0, 0x1b, 10, 0, 1, 2, 3};

  for (unsigned cause = 0; cause < 4; ++cause)
    {
      fail_frame = cause == 0;
      fail_buffer = cause == 1;
      queue_result = cause == 2 ? -ETIMEDOUT : cause == 3 ? -EAGAIN : 0;
      int expected = cause == 0 ? -ENOBUFS : cause == 1 ? -ENOMEM : -EAGAIN;
      assert(bt_att_try_notify(&conn, 10, value, sizeof(value), ready) == expected);
      assert(queued == cause && !frame_in_use && !buffer_in_use);
      assert(conn.notify_tx_ready == (cause >= 2 ? ready : NULL));

      fail_frame = fail_buffer = false;
      queue_result = 0;
      assert(bt_att_try_notify(&conn, 10, value, sizeof(value), ready) == sizeof(value));
      assert(queued == cause + 1 && buffer.len == sizeof(packet));
      assert(memcmp(buffer.bytes, packet, sizeof(packet)) == 0);
      bt_buf_release(&buffer);
      conn.notify_tx_ready = NULL; /* Simulate the TX worker taking its one-shot callback. */
    }

  conn.state = 0;
  assert(bt_att_try_notify(&conn, 10, value, sizeof(value), ready) == -ENOTCONN);
  assert(queued == 4 && !frame_in_use && !buffer_in_use);
  return 0;
}
