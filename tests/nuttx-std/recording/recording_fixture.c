/* Shared raw NOR lower-half fixture for ordinary recording apps. */
#include <nuttx/config.h>
#include <nuttx/fs/fs.h>
#include <nuttx/mtd/configdata.h>
#include <nuttx/mtd/mtd.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>
#include "recording_fixture.h"

static int provision_history(const char *key)
{
  const uint8_t provisioned[8] = {99};
  uint8_t history[8];
  struct config_data_s record =
  {
    .configdata = history,
    .len = sizeof(history),
  };
  if (strlen(key) >= sizeof(record.name))
    {
      return -EINVAL;
    }

  strcpy(record.name, key);
  int fd = open("/dev/config", O_RDWR);
  if (fd < 0)
    {
      return -errno;
    }

  int ret = ioctl(fd, CFGDIOC_GETCONFIG, (unsigned long)&record);
  if (ret >= 0)
    {
      ret = record.len == sizeof(history) &&
            memcmp(history, provisioned, sizeof(history)) == 0 ? 0 : -EINVAL;
      close(fd);
      return ret;
    }
  else if (errno != ENOENT)
    {
      ret = -errno;
      close(fd);
      return ret;
    }

  memcpy(history, provisioned, sizeof(history));
  record.len = sizeof(history);
  ret = ioctl(fd, CFGDIOC_SETCONFIG, (unsigned long)&record);
  ret = ret < 0 ? -errno : ret;
  close(fd);
  return ret;
}

int recording_fixture_register(uint8_t *settings_memory, size_t settings_size,
                               uint8_t *record_memory, size_t record_size,
                               const char *key, const char *raw,
                               const char *partition)
{
  struct mtd_dev_s *settings = rammtd_initialize(settings_memory, settings_size);
  struct mtd_dev_s *records = rammtd_initialize(record_memory, record_size);
  if (settings == NULL || records == NULL)
    {
      return -ENOMEM;
    }

  int ret = mtdconfig_register(settings);
  if (ret >= 0)
    {
      ret = provision_history(key);
    }
  if (ret >= 0)
    {
      ret = register_mtddriver(raw, records, 0666, NULL);
    }
  if (ret >= 0)
    {
      ret = register_mtdpartition(partition, 0666, raw, 0,
                                  record_size / CONFIG_RAMMTD_BLOCKSIZE);
    }
  return ret;
}
