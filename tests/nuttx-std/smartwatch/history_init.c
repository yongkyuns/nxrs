/* Native watch models and explicit, separate volatile lab NOR regions. */
#include <nuttx/config.h>
#include <nuttx/fs/fs.h>
#include <nuttx/mtd/configdata.h>
#include <nuttx/mtd/mtd.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mount.h>
#include <unistd.h>

static uint8_t g_settings[16384];
static uint8_t g_records[8192];

int tracker_sim_imu_register(void);
int ppg_fixture_register_clocked(void);
int temperature_fixture_register(int bus);
int nsh_main(int argc, char *argv[]);

static int register_storage(void)
{
  memset(g_settings, 0xff, sizeof(g_settings));
  memset(g_records, 0xff, sizeof(g_records));
  struct mtd_dev_s *settings = rammtd_initialize(g_settings, sizeof(g_settings));
  struct mtd_dev_s *records = rammtd_initialize(g_records, sizeof(g_records));
  if (settings == NULL || records == NULL)
    {
      return -ENOMEM;
    }

  int ret = mtdconfig_register(settings);
  if (ret < 0)
    {
      return ret;
    }

  uint8_t history[8] = {99};
  struct config_data_s record =
  {
    .name = "watch.history-id",
    .configdata = history,
    .len = sizeof(history),
  };
  int fd = open("/dev/config", O_RDWR);
  if (fd < 0)
    {
      return -errno;
    }

  ret = ioctl(fd, CFGDIOC_SETCONFIG, (unsigned long)&record);
  ret = ret < 0 ? -errno : ret;
  close(fd);
  if (ret >= 0)
    {
      ret = register_mtddriver("/dev/watch-flash", records, 0666, NULL);
    }
  if (ret >= 0)
    {
      ret = register_mtdpartition("/dev/watch-records", 0666,
                                  "/dev/watch-flash", 0,
                                  sizeof(g_records) / CONFIG_RAMMTD_BLOCKSIZE);
    }
  return ret;
}

int smartwatch_history_init(int argc, char *argv[])
{
  int ret = tracker_sim_imu_register();
  if (ret >= 0)
    {
      ret = ppg_fixture_register_clocked();
    }
  if (ret >= 0)
    {
      ret = temperature_fixture_register(1);
    }
  if (ret >= 0)
    {
      ret = register_storage();
    }
  if (ret >= 0 && mount(NULL, "/watch-fixture", "hostfs", 0, "fs=.") < 0)
    {
      ret = -errno;
    }
  return ret < 0 ? ret : nsh_main(argc, argv);
}
