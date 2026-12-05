/* Fixture-only adapter to the real pinned NuttX note encoder and ring. */
#include <nuttx/config.h>
#include <nuttx/sched_note.h>
#include <nuttx/note/noteram_driver.h>
#include <sys/ioctl.h>
#include <sys/types.h>
#include <fcntl.h>
#include <errno.h>
#include <stddef.h>
#include <stdint.h>
#include <unistd.h>

extern void study_raw(const uint8_t *bytes, size_t len);

int study_note_begin(void)
{
  unsigned int mode = NOTERAM_MODE_READ_BINARY;
  int fd = open("/dev/note/ram", O_RDONLY | O_NONBLOCK);
  if (fd < 0) return -1;
  if (ioctl(fd, NOTERAM_SETREADMODE, (unsigned long)&mode) < 0 ||
      ioctl(fd, NOTERAM_CLEAR, 0) < 0)
    {
      close(fd);
      return -1;
    }

  /* ABI witness, not part of the logging wire payload. Native byte order.
   * Host decoder verifies this before interpreting the following notes.
   */
  const uint32_t layout[] =
    {
      0x31544e4e, 20 * sizeof(uint32_t),
      sizeof(struct note_common_s), SIZEOF_NOTE_PRINTF(0),
      offsetof(struct note_printf_s, npt_data),
      offsetof(struct note_printf_s, npt_fmt),
      offsetof(struct note_printf_s, npt_ip),
      offsetof(struct note_printf_s, npt_tag),
      offsetof(struct note_printf_s, npt_type),
      sizeof(void *), sizeof(clock_t),
      offsetof(struct note_common_s, nc_systime),
      sizeof(pid_t), offsetof(struct note_common_s, nc_pid),
      NOTE_DUMP_PRINTF, NOTE_TAG_LOG_INFO, sizeof(long), sizeof(int),
      sizeof(double), sizeof(long long)
    };
  study_raw((const uint8_t *)layout, sizeof(layout));
  return fd;
}

void study_note_scalar(void)
{
  volatile uint32_t seq = 42;
  volatile uint8_t sat = 12;
  volatile int32_t rssi = -73;
  volatile uint64_t uptime = UINT64_C(10000000001);
  sched_note_printf(NOTE_TAG_LOG_INFO, "link online");
  sched_note_printf(NOTE_TAG_LOG_INFO,
                    "seq=%u sat=%u rssi=%d uptime=%llu",
                    (unsigned int)seq, (unsigned int)sat, (int)rssi,
                    (unsigned long long)uptime);
}

void study_note_rich(void)
{
  volatile double lat = 43.6426;
  volatile float hdop = 0.85f;
  volatile unsigned int attempts = 3;
  volatile unsigned int registered = 1;
  char label[] = "net-ready";
  sched_note_printf(NOTE_TAG_LOG_INFO, "lat=%.6g hdop=%.2g",
                    (double)lat, (double)hdop);
  sched_note_printf(NOTE_TAG_LOG_INFO,
                    "state=Online { attempts: %u, registered: %s }",
                    (unsigned int)attempts, registered ? "true" : "false");
  sched_note_printf(NOTE_TAG_LOG_INFO, "tag=%s", label);
}

int study_note_end(int fd)
{
  uint8_t record[256];
  ssize_t n;
  while ((n = read(fd, record, sizeof(record))) > 0)
    {
      study_raw(record, (size_t)n);
    }
  if (n < 0 && errno != EAGAIN)
    {
      close(fd);
      return -1;
    }
  return close(fd);
}
