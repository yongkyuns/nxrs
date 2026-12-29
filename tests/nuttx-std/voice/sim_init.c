/* Device-level fixture for the ordinary voice firmware. No app callbacks. */
#include <nuttx/config.h>
#include <builtin/builtin.h>
#include <nuttx/audio/audio_fake.h>
#include <nuttx/fs/fs.h>
#include <nuttx/i2c/i2c_master.h>
#include <nuttx/leds/userled.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mount.h>
#include <time.h>
#include <unistd.h>
#include "recording_fixture.h"

static uint8_t g_settings[16384];
static uint8_t g_records[65536];
static bool g_indicator;
static bool g_charged_reported;
static uint8_t g_power_snapshot;

static unsigned long long now_us(void)
{
  struct timespec now;
  clock_gettime(CLOCK_MONOTONIC, &now);
  return (unsigned long long)now.tv_sec * 1000000 + now.tv_nsec / 1000;
}

/* Read the host-controlled power state through the modeled PMIC registers.
 * The real I2C adapter, chip driver, battery HAL and voice owner all run. */
static int transfer(struct i2c_master_s *dev, struct i2c_msg_s *msgs,
                    int count)
{
  if (count != 2 || msgs[0].addr != 0x34 || msgs[0].length != 1 ||
      (msgs[0].flags & I2C_M_READ) || msgs[1].addr != 0x34 ||
      !(msgs[1].flags & I2C_M_READ))
    {
      return -EINVAL;
    }

  uint8_t reg = msgs[0].buffer[0];
  if (reg == 0 && msgs[1].length == 2)
    {
      uint8_t requested;
      int fd = open("/audio-fixture/power.bin", O_RDONLY);
      if (fd < 0)
        {
          return -EIO;
        }
      ssize_t length = read(fd, &requested, 1);
      close(fd);
      if (length != 1)
        {
          return -EIO;
        }

      /* Snapshot all the gauge registers together. On the controlled
       * discharge case the next periodic refresh sees depletion, even if
       * the host is delayed after observing capture start. */
      g_power_snapshot = requested == 1 && g_charged_reported ? 2 : requested;
      g_charged_reported = requested == 1;
      printf("voice-lab power-time %u %llu\nvoice-lab power %u\n",
             (unsigned int)g_power_snapshot, now_us(),
             (unsigned int)g_power_snapshot);
    }

  uint8_t mode = g_power_snapshot;
  if (mode > 3)
    {
      return -EIO;
    }

  uint8_t *data = msgs[1].buffer;
  if (reg == 0 && msgs[1].length == 2)
    {
      /* 0: external only, 1: charged cell, 2: depleted, 3: charging. */
      data[0] = mode == 0 ? 0x20 : mode == 3 ? 0x28 : 0x08;
      data[1] = mode == 0 ? 0 : mode == 3 ? 0x20 : 0x40;
    }
  else if (reg == 0x18 && msgs[1].length == 1)
    {
      data[0] = 8;
    }
  else if (reg == 0xa4 && msgs[1].length == 1)
    {
      data[0] = mode == 1 ? 60 : 5;
    }
  else
    {
      return -EINVAL;
    }
  return 0;
}

static const struct i2c_ops_s g_i2c_ops = { .transfer = transfer };
static struct i2c_master_s g_i2c = { .ops = &g_i2c_ops };

static userled_set_t supported(const struct userled_lowerhalf_s *lower)
{
  return 1;
}

static void setled(const struct userled_lowerhalf_s *lower, int led, bool on)
{
  if (led == 0 && on != g_indicator)
    {
      g_indicator = on;
      printf("voice-lab LED-time %d %llu\nvoice-lab LED %d\n", on, now_us(), on);
    }
}

static void setall(const struct userled_lowerhalf_s *lower, userled_set_t set)
{
  setled(lower, 0, (set & 1) != 0);
}

static const struct userled_lowerhalf_s g_led =
{
  .ll_supported = supported,
  .ll_setled = setled,
  .ll_setall = setall,
};

static int register_devices(void)
{
  /* Explicit volatile fixture initialization; independent storage regions. */
  memset(g_settings, 0xff, sizeof(g_settings));
  memset(g_records, 0xff, sizeof(g_records));
  int ret = recording_fixture_register(g_settings, sizeof(g_settings),
                                   g_records, sizeof(g_records),
                                   "voice.history-id", "/dev/voice-flash",
                                   "/dev/voice-records");
  if (ret >= 0)
    {
      ret = i2c_register(&g_i2c, 0);
    }
  /* CONFIG_UINPUT_BUTTONS registers /dev/ubutton at driver startup. */
  if (ret >= 0)
    {
      ret = userled_register("/dev/userleds", &g_led);
    }
  if (ret >= 0)
    {
      ret = audio_fake_initialize();
    }
  return ret;
}

int nsh_main(int argc, char *argv[]);

int voice_sim_init(int argc, char *argv[])
{
  int ret = register_devices();
  if (ret < 0)
    {
      printf("voice-lab registration failed: %d\n", ret);
      return ret;
    }
  if (mount(NULL, "/audio-fixture", "hostfs", 0, "fs=.") < 0)
    {
      printf("voice-lab mount failed: %d\n", errno);
      return -errno;
    }

  /* Use the registered firmware entry and its declared priority/stack,
   * without enabling background NSH commands in the firmware builder. */
  char *args[] = { "voice_wearable", NULL };
  if (exec_builtin(args[0], args, NULL) < 0)
    {
      printf("voice-lab startup failed: %d\n", errno);
      return -errno;
    }

  return nsh_main(argc, argv);
}
