/* Shared raw NOR lower-half fixture for the ordinary voice entry. */
#ifndef VOICE_STORAGE_FIXTURE_H
#define VOICE_STORAGE_FIXTURE_H
#include <nuttx/config.h>
#include <nuttx/mtd/configdata.h>
#include <nuttx/mtd/mtd.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>

static int provision_history(void)
{
  const uint8_t provisioned[8] = {99};
  uint8_t history[8];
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

static int voice_register_storage(uint8_t *settings_memory, size_t settings_size,
                                  uint8_t *record_memory, size_t record_size)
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
                                  record_size / CONFIG_RAMMTD_BLOCKSIZE);
    }
  return ret;
}
#endif
