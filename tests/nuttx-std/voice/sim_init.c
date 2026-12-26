/* Device-level fixture for the ordinary voice firmware. No app callbacks. */
#include <nuttx/config.h>
#include <builtin/builtin.h>
#include <nuttx/audio/audio_fake.h>
#include <nuttx/fs/fs.h>
#include <nuttx/i2c/i2c_master.h>
#include <nuttx/leds/userled.h>
#include <nuttx/mtd/configdata.h>
#include <nuttx/mtd/mtd.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mount.h>
#include <unistd.h>

static uint8_t g_settings[16384];
static uint8_t g_records[65536];
static bool g_indicator;

/* AXP2101 status: explicit external power, no battery fitted. */
static int transfer(struct i2c_master_s *dev, struct i2c_msg_s *msgs,
                    int count)
{
  if (count != 2 || msgs[0].addr != 0x34 || msgs[0].length != 1 ||
      (msgs[0].flags & I2C_M_READ) || msgs[0].buffer[0] != 0 ||
      msgs[1].addr != 0x34 || msgs[1].length != 2 ||
      !(msgs[1].flags & I2C_M_READ))
    {
      return -EINVAL;
    }

  msgs[1].buffer[0] = 0x20;
  msgs[1].buffer[1] = 0;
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
      printf("voice-lab LED %d\n", on);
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

static int provision_history(void)
{
  uint8_t history[8] = {99};
  struct config_data_s record =
  {
    .name = "voice.history-id",
    .configdata = history,
    .len = sizeof(history),
  };
  int fd = open("/dev/config", O_RDWR);
  if (fd < 0)
    {
      return -errno;
    }

  int ret = ioctl(fd, CFGDIOC_SETCONFIG, (unsigned long)&record);
  ret = ret < 0 ? -errno : ret;
  close(fd);
  return ret;
}

static int register_devices(void)
{
  /* Explicit volatile fixture initialization; independent storage regions. */
  memset(g_settings, 0xff, sizeof(g_settings));
  memset(g_records, 0xff, sizeof(g_records));
  struct mtd_dev_s *settings = rammtd_initialize(g_settings, sizeof(g_settings));
  struct mtd_dev_s *records = rammtd_initialize(g_records, sizeof(g_records));
  if (settings == NULL || records == NULL)
    {
      return -ENOMEM;
    }

  int ret = mtdconfig_register(settings);
  if (ret >= 0)
    {
      ret = provision_history();
    }
  if (ret >= 0)
    {
      ret = register_mtddriver("/dev/voice-flash", records, 0666, NULL);
    }
  if (ret >= 0)
    {
      ret = register_mtdpartition("/dev/voice-records", 0666,
                                  "/dev/voice-flash", 0,
                                  sizeof(g_records) / CONFIG_RAMMTD_BLOCKSIZE);
    }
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
