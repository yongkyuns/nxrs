/* External H4 controller and finite host-random test input. */
#include <nuttx/config.h>
#include <nuttx/fs/fs.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#include <errno.h>
#include <nuttx/mutex.h>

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

int wearable_peer_register(void)
{
  int ret = register_driver("/dev/fixture-entropy", &entropy_ops, 0444, NULL);
  if (ret >= 0)
    {
      ret = h4_test_register();
    }
  return ret;
}
