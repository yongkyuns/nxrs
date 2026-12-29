/* Qualification-only: simulate a notification admission stall on the second
 * tracker lifetime. The first lifetime measures normal radio throughput.
 */
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>
#include <syslog.h>
#include <time.h>

struct bt_conn_s;

/* The native advertising stop is called when the peripheral owner drops.
 * The fixture joins that owner before starting another tracker lifetime.
 */
static unsigned int lifetime = 1;
static uint64_t started;
static bool short_reported;
static bool long_reported;

int __real_bt_stop_advertising(void);

int __wrap_bt_stop_advertising(void)
{
  int ret = __real_bt_stop_advertising();
  lifetime++;
  started = 0;
  short_reported = false;
  long_reported = false;
  return ret;
}

int __real_bt_att_try_notify(struct bt_conn_s *connection, uint16_t handle,
                             const uint8_t *data, size_t count,
                             void (*ready)(uint16_t));

int __wrap_bt_att_try_notify(struct bt_conn_s *connection, uint16_t handle,
                             const uint8_t *data, size_t count,
                             void (*ready)(uint16_t))
{
  if (lifetime == 2)
    {
      struct timespec now;
      clock_gettime(CLOCK_MONOTONIC, &now);
      uint64_t milliseconds = (uint64_t)now.tv_sec * 1000 +
                              now.tv_nsec / 1000000;
      if (started == 0)
        {
          started = milliseconds;
        }

      uint64_t elapsed = milliseconds - started;
      if ((elapsed >= 15000 && elapsed < 20000) ||
          (elapsed >= 45000 && elapsed < 95000))
        {
          bool *reported = elapsed < 20000 ? &short_reported : &long_reported;
          if (!*reported)
            {
              *reported = true;
              syslog(LOG_INFO, "NXRS_BLE_STALL duration_ms=%u\n",
                     elapsed < 20000 ? 5000 : 50000);
            }

          return -EAGAIN;
        }
    }

  return __real_bt_att_try_notify(connection, handle, data, count, ready);
}
