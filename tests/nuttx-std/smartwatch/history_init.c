/* Native watch models and explicit, separate volatile lab NOR regions. */
#include <nuttx/config.h>
#include <nuttx/fs/fs.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mount.h>
#include <unistd.h>
#include "recording_fixture.h"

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
  return recording_fixture_register(g_settings, sizeof(g_settings),
                                    g_records, sizeof(g_records),
                                    "watch.history-id", "/dev/watch-flash",
                                    "/dev/watch-records");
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
