/* Fixture-only native-header binding and byte capture; no runtime formatter. */
#include <nuttx/config.h>
#include <nuttx/syslog/syslog.h>
#include <sys/types.h>
#include <syslog.h>
#include <fcntl.h>
#include <errno.h>
#include <stdint.h>
#include <unistd.h>

static int send_bytes(const char *bytes, size_t len)
{
  while (len)
    {
      ssize_t n = write(STDOUT_FILENO, bytes, len);
      if (n < 0 && errno == EINTR) continue;
      if (n <= 0) return -1;
      bytes += n;
      len -= n;
    }
  return 0;
}

int study_begin(void)
{
  char discard[256];
  int fd = open("/dev/kmsg", O_RDONLY | O_NONBLOCK);
  ssize_t count;
  if (fd < 0) return -1;
  do
    {
      count = read(fd, discard, sizeof(discard));
    }
  while (count > 0 || (count < 0 && errno == EINTR));
  if (count < 0 && errno != EAGAIN)
    {
      close(fd);
      return -1;
    }
  setlogmask(LOG_UPTO(LOG_DEBUG));
  if (send_bytes("NXRS_LOGGING_BEGIN\n", 19) < 0)
    {
      close(fd);
      return -1;
    }
  return fd;
}

void study_syslog(const uint8_t *bytes, size_t len)
{
  syslog(LOG_INFO, "%.*s", (int)len, bytes);
}

void study_raw(const uint8_t *bytes, size_t len)
{
  syslog_write((const char *)bytes, len);
}

int study_end(int fd)
{
  static const char hex[] = "0123456789abcdef";
  uint8_t bytes[128];
  char encoded[256];
  ssize_t count;
  if (send_bytes("NXRS_LOGGING_HEX ", 17) < 0) goto fail;
  for (;;)
    {
      count = read(fd, bytes, sizeof(bytes));
      if (count < 0 && errno == EINTR) continue;
      if (count < 0 && errno != EAGAIN) goto fail;
      if (count <= 0) break;
      for (ssize_t i = 0; i < count; ++i)
        {
          encoded[i * 2] = hex[bytes[i] >> 4];
          encoded[i * 2 + 1] = hex[bytes[i] & 15];
        }
      if (send_bytes(encoded, count * 2) < 0) goto fail;
    }
  close(fd);
  return send_bytes("\nNXRS_LOGGING_DONE\n", 19);
fail:
  close(fd);
  return -1;
}
