/* SPDX-License-Identifier: Apache-2.0 */
/* Native USERLED endpoint for the board-wired AXP2101 charge indicator. */
#include <nuttx/config.h>
#include <nuttx/fs/fs.h>
#include <nuttx/i2c/i2c_master.h>
#include <nuttx/leds/userled.h>
#include <nuttx/mutex.h>
#include <errno.h>
#include <syslog.h>
#include "esp32s3_i2c.h"
#include "cores3_i2c.h"

#define AXP_ADDRESS 0x34
#define CHGLED 0x69
#define LED_MASK 0x37 /* CHGLED enabled, manual function, output mode */
#define LED_OFF 0x05
#define LED_ON 0x35

static struct i2c_master_s *g_bus;
static mutex_t g_lock = NXMUTEX_INITIALIZER;
static bool g_open;
static uint8_t g_saved;

/* Do not touch battery charging configuration or other AXP2101 registers. */

static int read_led(uint8_t *value)
{
  struct i2c_config_s config = { .frequency = I2C_SPEED_STANDARD,
    .address = AXP_ADDRESS, .addrlen = 7 };
  uint8_t reg = CHGLED;
  return i2c_writeread(g_bus, &config, &reg, 1, value, 1);
}

static int write_led(uint8_t expected)
{
  int ret = cores3_set_bits(g_bus, AXP_ADDRESS, CHGLED, LED_MASK, expected);
  if (ret >= 0)
    {
      uint8_t state;
      ret = read_led(&state);
      if (ret >= 0 && (state & LED_MASK) != expected)
        {
          ret = -EIO;
        }
    }
  return ret < 0 ? ret : 0;
}

static int led_open(struct file *filep)
{
  int ret = nxmutex_lock(&g_lock);
  if (ret < 0) return ret;
  if (g_open) ret = -EBUSY;
  else
    {
      ret = read_led(&g_saved);
      if (ret >= 0) g_open = true;
    }
  nxmutex_unlock(&g_lock);
  return ret < 0 ? ret : 0;
}

static int led_close(struct file *filep)
{
  int ret = nxmutex_lock(&g_lock);
  if (ret < 0)
    {
      syslog(LOG_ERR, "CoreS3 charge LED close lock failed: %d\n", ret);
      /* The active lease remains quarantined; VFS must release the inode. */
      return 0;
    }
  ret = write_led(g_saved & LED_MASK);
  if (ret >= 0)
    {
      g_open = false;
    }
  else
    {
      syslog(LOG_ERR, "CoreS3 charge LED restore failed: %d\n", ret);
    }
  nxmutex_unlock(&g_lock);
  /* NuttX discards the descriptor even on a close error and would retain the
   * inode reference. Keep g_open set after failed restoration and log it. */
  return 0;
}

static int led_ioctl(struct file *filep, int cmd, unsigned long arg)
{
  const struct userled_s *request;
  bool on;
  switch (cmd)
    {
      case ULEDIOC_SUPPORTED:
        if (!arg) return -EINVAL;
        *(userled_set_t *)arg = 1;
        return 0;
      case ULEDIOC_SETLED:
        if (!arg) return -EINVAL;
        request = (const struct userled_s *)arg;
        if (request->ul_led != 0) return -EINVAL;
        on = request->ul_on;
        break;
      case ULEDIOC_SETALL:
        if (arg > 1) return -EINVAL;
        on = arg != 0;
        break;
      default:
        return -ENOTTY;
    }
  int ret = nxmutex_lock(&g_lock);
  if (ret < 0) return ret;
  ret = write_led(on ? LED_ON : LED_OFF);
  nxmutex_unlock(&g_lock);
  return ret < 0 ? ret : 0;
}

static const struct file_operations g_led_ops =
{
  .open = led_open,
  .close = led_close,
  .ioctl = led_ioctl,
};

int cores3_red_led_initialize(void)
{
  g_bus = esp32s3_i2cbus_initialize(0);
  if (!g_bus) return -ENODEV;
  int ret = register_driver("/dev/userleds", &g_led_ops, 0660, NULL);
  if (ret < 0) esp32s3_i2cbus_uninitialize(g_bus);
  return ret;
}
