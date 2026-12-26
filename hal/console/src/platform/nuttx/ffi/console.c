/* Mechanical console ABI translation; Rust owns descriptor and deadlines. */
#include <nuttx/config.h>
#include <errno.h>
#include <stdint.h>
#include <poll.h>
#include <sys/ioctl.h>
#include <termios.h>

int console_nonblocking(int descriptor)
{
#if !defined(CONFIG_SERIAL_CONSOLE_TXBUFSIZE) || \
    CONFIG_SERIAL_CONSOLE_TXBUFSIZE < 2
  /* The ring reserves one byte; it must admit a nonempty record. */
  (void)descriptor;
  errno = EINVAL;
  return -1;
#else
  int enabled = 1;
  return ioctl(descriptor, FIONBIO, (unsigned long)(uintptr_t)&enabled);
#endif
}

int console_ready(int descriptor)
{
  struct pollfd fd = { .fd = descriptor, .events = POLLIN };
  int result = poll(&fd, 1, 0);
  if (result < 0) return errno == EINTR ? 0 : -1;
  if (fd.revents & (POLLERR | POLLHUP | POLLNVAL))
    {
      errno = (fd.revents & POLLNVAL) ? EBADF : EIO;
      return -1;
    }
  return (fd.revents & POLLIN) != 0;
}

int console_wait(int descriptor, int writing, int timeout_ms)
{
  short event = writing ? POLLOUT : POLLIN;
  struct pollfd fd = { .fd = descriptor, .events = event };
  int result = poll(&fd, 1, timeout_ms);
  if (result < 0) return errno == EINTR ? 0 : -1;
  if (fd.revents & (POLLERR | POLLHUP | POLLNVAL))
    {
      errno = (fd.revents & POLLNVAL) ? EBADF : EIO;
      return -1;
    }
  return (fd.revents & event) != 0;
}

int console_write_room(int descriptor)
{
  int bytes = 0;
  if (ioctl(descriptor, FIONSPACE, (unsigned long)(uintptr_t)&bytes) < 0)
    return -1;
  return bytes;
}

int console_mode(int descriptor, uint32_t saved[6], int raw)
{
  struct termios value;
  _Static_assert(sizeof(tcflag_t) <= sizeof(uint32_t), "termios flags");
  if (tcgetattr(descriptor, &value) < 0) return -1;
  if (raw)
    {
      saved[0] = value.c_iflag; saved[1] = value.c_oflag;
      saved[2] = value.c_lflag; saved[3] = value.c_cflag;
      saved[4] = value.c_cc[VMIN]; saved[5] = value.c_cc[VTIME];
      cfmakeraw(&value);
      value.c_cc[VMIN] = 1; value.c_cc[VTIME] = 0;
    }
  else
    {
      value.c_iflag = saved[0]; value.c_oflag = saved[1];
      value.c_lflag = saved[2]; value.c_cflag = saved[3];
      value.c_cc[VMIN] = saved[4]; value.c_cc[VTIME] = saved[5];
    }
  return tcsetattr(descriptor, TCSANOW, &value);
}
