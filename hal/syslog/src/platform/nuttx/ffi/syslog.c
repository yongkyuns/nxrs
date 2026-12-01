/* Native configuration, path and byte-write ABI only. */
#include <nuttx/config.h>
#include <nuttx/syslog/syslog.h>
#include <errno.h>
#include <stddef.h>
#include <sys/types.h>

/* The pinned RAMLOG header is two uint32_t fields (8 bytes). A 4096-byte
 * payload keeps head/tail modulo correct across uint32_t wrap. The qualified
 * product reserves 4104 total bytes and uses only this static native channel.
 */
#if defined(CONFIG_BUILD_FLAT) && defined(CONFIG_SYSLOG) && defined(CONFIG_RAMLOG) && \
    defined(CONFIG_RAMLOG_SYSLOG) && defined(CONFIG_RAMLOG_NONBLOCKING) && \
    defined(CONFIG_SYSLOG_DEVPATH) && CONFIG_RAMLOG_BUFSIZE == 4104 && \
    CONFIG_SYSLOG_MAX_CHANNELS == 1 && !defined(CONFIG_SMP) && \
    !defined(CONFIG_ARCH_SYSLOG) && !defined(CONFIG_SYSLOG_NONE) && \
    !defined(CONFIG_SYSLOG_REGISTER) && !defined(CONFIG_SYSLOG_IOCTL) && \
    !defined(CONFIG_SYSLOG_INTBUFFER) && !defined(CONFIG_SYSLOG_DEFAULT) && \
    !defined(CONFIG_SYSLOG_CHAR) && !defined(CONFIG_SYSLOG_CHARDEV) && \
    !defined(CONFIG_SYSLOG_CONSOLE) && !defined(CONFIG_CONSOLE_SYSLOG) && \
    !defined(CONFIG_SYSLOG_FILE) && !defined(CONFIG_SYSLOG_STREAM) && \
    !defined(CONFIG_SYSLOG_RPMSG) && !defined(CONFIG_SYSLOG_RPMSG_SERVER) && \
    !defined(CONFIG_SYSLOG_RTT) && !defined(CONFIG_SYSLOG_CDCACM) && \
    !defined(CONFIG_SYSLOG_TO_SCHED_NOTE)
#  define SYSLOG_ADMITTED 1
#else
#  define SYSLOG_ADMITTED 0
#endif

int syslog_admit(void)
{
#if SYSLOG_ADMITTED
  return 0;
#else
  errno = EINVAL;
  return -1;
#endif
}

const char *syslog_device_path(void)
{
#if SYSLOG_ADMITTED
  return CONFIG_SYSLOG_DEVPATH;
#else
  return NULL;
#endif
}

ssize_t syslog_submit(const unsigned char *bytes, size_t len)
{
#if SYSLOG_ADMITTED
  ssize_t result = syslog_write((const char *)bytes, len);
  if (result < 0)
    {
      errno = -result;
      return -1;
    }

  return result;
#else
  (void)bytes;
  (void)len;
  errno = EINVAL;
  return -1;
#endif
}
