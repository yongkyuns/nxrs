/* External H4 controller and finite host-random test input. */
#include <nuttx/config.h>
#include <nuttx/fs/fs.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#include <errno.h>
#include <nuttx/mutex.h>
#include <nuttx/irq.h>
#include <nuttx/wireless/bluetooth/bt_core.h>
#include <nuttx/wireless/bluetooth/bt_hci.h>
#include <wireless/bluetooth/bt_conn.h>

int h4_test_register(void);

#define ENTROPY_SIZE 65536
static size_t g_offset;
static mutex_t g_lock = NXMUTEX_INITIALIZER;

static ssize_t read_entropy(struct file *file, char *buffer, size_t len)
{
  int ret = nxmutex_trylock(&g_lock);
  if (ret < 0)
    {
      return ret;
    }

  size_t remaining = ENTROPY_SIZE - g_offset;
  if (len > remaining)
    {
      nxmutex_unlock(&g_lock);
      return -EAGAIN;
    }

  memcpy(buffer, (const uint8_t *)0x60040000 + g_offset, len);
  g_offset += len;
  nxmutex_unlock(&g_lock);
  return len;
}

static const struct file_operations entropy_ops =
{
  .read = read_entropy,
};

/* Query whether any native slot still has a peer address. The host clears
 * that address on final reference release, including for disconnected links.
 * This fixture runs on the single-core Nordic target. */
static ssize_t read_link(struct file *file, char *buffer, size_t len)
{
  if (file->f_pos >= 2 || len == 0)
    {
      return 0;
    }

  irqstate_t flags = enter_critical_section();
  bool retained = false;
  for (int state = BT_CONN_DISCONNECTED; state <= BT_CONN_DISCONNECT; state++)
    {
      struct bt_conn_s *conn = bt_conn_lookup_state(BT_ADDR_LE_ANY, state);
      if (conn != NULL)
        {
          bt_conn_release(conn);
          retained = true;
          break;
        }
    }
  leave_critical_section(flags);

  const char *status = retained ? "1\n" : "0\n";
  size_t available = 2 - file->f_pos;
  size_t count = len < available ? len : available;
  memcpy(buffer, status + file->f_pos, count);
  file->f_pos += count;
  return count;
}

static const struct file_operations link_ops =
{
  .read = read_link,
};

int wearable_peer_register(void)
{
  int ret = register_driver("/dev/fixture-entropy", &entropy_ops, 0444, NULL);
  if (ret >= 0)
    {
      ret = register_driver("/dev/fixture-link", &link_ops, 0444, NULL);
    }
  if (ret >= 0)
    {
      ret = h4_test_register();
    }
  return ret;
}
