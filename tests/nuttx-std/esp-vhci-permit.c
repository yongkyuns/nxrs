/* Exercise the actual ESP32-S3 VHCI send and completion functions. */
#include <assert.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <errno.h>

#define H4_HEADER_SIZE 1
#define H4_CMD 1
#define H4_ACL 2
#define H4_ISO 5
#define BLE_BUF_SIZE 256
#define BLE_SEND_TIMEOUT_MS 100
#define MSEC2TICK(ms) (ms)
#define wlinfo(...) ((void)0)
#define syslog(...) ((void)0)

typedef int sem_t;
typedef bool mutex_t;
typedef int atomic_t;
enum bt_buf_type_e { BT_CMD, BT_ACL_OUT, BT_ISO_OUT };
struct bt_driver_s { unsigned head_reserve; };
/* TYPES */
static struct esp32s3_ble_priv_s g_ble_priv = {
  .drv = { .head_reserve = 1 }, .send_sem = 1
};
static bool available = true, inline_completion;
static unsigned submissions;
static uint8_t last_header;
static void esp32s3_ble_send_ready(void);

static int nxmutex_lock(mutex_t *lock) { assert(!*lock); *lock = true; return 0; }
static void nxmutex_unlock(mutex_t *lock) { assert(*lock); *lock = false; }
static int nxsem_tickwait_uninterruptible(sem_t *sem, int ticks)
{
  assert(g_ble_priv.send_lock && ticks == BLE_SEND_TIMEOUT_MS);
  if (!*sem) return -ETIMEDOUT;
  --*sem;
  return 0;
}
static void nxsem_post(sem_t *sem) { assert(*sem == 0); ++*sem; }
static int atomic_xchg(atomic_t *value, int next)
{ int old = *value; *value = next; return old; }
static void atomic_set_release(atomic_t *value, int next) { *value = next; }
static bool esp32s3_vhci_host_check_send_available(void) { return available; }
static void esp32s3_vhci_host_send_packet(uint8_t *data, size_t len)
{
  assert(g_ble_priv.send_lock && g_ble_priv.send_in_flight && len == 2);
  ++submissions;
  last_header = data[0];
  if (inline_completion) esp32s3_ble_send_ready();
}
/* FUNCTIONS */

int main(void)
{
  uint8_t frame[2] = {0, 42};
  struct bt_driver_s *driver = &g_ble_priv.drv;
  esp32s3_ble_send_ready(); /* Callback without an accepted packet. */
  assert(esp32s3_ble_send(driver, BT_ACL_OUT, frame + 1, 1) == 1);
  assert(submissions == 1 && last_header == H4_ACL);
  assert(esp32s3_ble_send(driver, BT_CMD, frame + 1, 1) == -ETIMEDOUT);
  assert(submissions == 1 && g_ble_priv.send_in_flight && !g_ble_priv.send_sem);
  esp32s3_ble_send_ready();
  esp32s3_ble_send_ready(); /* Duplicate completion cannot add another permit. */
  available = false;
  assert(esp32s3_ble_send(driver, BT_CMD, frame + 1, 1) == -EAGAIN);
  assert(submissions == 1 && !g_ble_priv.send_in_flight && g_ble_priv.send_sem == 1);
  available = inline_completion = true;
  assert(esp32s3_ble_send(driver, BT_CMD, frame + 1, 1) == 1);
  assert(submissions == 2 && last_header == H4_CMD && g_ble_priv.send_sem == 1);
  assert(esp32s3_ble_send(driver, BT_ACL_OUT, frame + 1, 1) == 1);
  assert(submissions == 3 && !g_ble_priv.send_in_flight && !g_ble_priv.send_lock);
  return 0;
}
