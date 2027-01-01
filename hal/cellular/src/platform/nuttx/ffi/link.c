/* Target termios, poll and TUN control ABI. */
#include <nuttx/config.h>
#include <net/if.h>
#include <netinet/in.h>
#include <netutils/netlib.h>
#include <nuttx/net/tun.h>
#include <sys/ioctl.h>
#include <fcntl.h>
#include <poll.h>
#include <stdint.h>
#include <string.h>
#include <termios.h>

_Static_assert(IFNAMSIZ == 16, "interface name ABI");

uint32_t cellular_interface_index(const char *name)
{
#ifdef CONFIG_NETDEV_IFINDEX
  return if_nametoindex(name);
#else
  (void)name;
  return 0;
#endif
}

int cellular_nonblock(void)
{
  return O_NONBLOCK;
}

int cellular_raw(int fd)
{
  struct termios term;
  if (tcgetattr(fd, &term) < 0)
    {
      return -1;
    }
  cfmakeraw(&term);
  term.c_cflag = (term.c_cflag & ~(CSIZE | CSTOPB | PARENB)) | CS8 | CLOCAL | CREAD;
#ifdef CRTSCTS
  term.c_cflag &= ~CRTSCTS;
#endif
  term.c_cc[VMIN] = 1;
  term.c_cc[VTIME] = 0;
  if (tcsetattr(fd, TCSANOW, &term) < 0)
    {
      return -1;
    }
  /* A managed retry retains the descriptor. Discard bytes from the retired
   * modem protocol before starting a fresh command exchange. */
  return tcflush(fd, TCIFLUSH);
}

/* Each descriptor uses bit 0 for read and bit 1 for write. */
static short poll_events(int interest)
{
  return (interest & 1 ? POLLIN : 0) | (interest & 2 ? POLLOUT : 0);
}

static int ready_events(short events, int interest)
{
  /* Let the I/O operation report descriptor errors and hangups. */
  if (events & (POLLERR | POLLHUP | POLLNVAL))
    {
      return interest & 3;
    }
  return (events & POLLIN ? 1 : 0) | (events & POLLOUT ? 2 : 0);
}

int cellular_poll(int uart, int tun, int stop, int interest, int ms)
{
  short uart_events = poll_events(interest);
  short tun_events = poll_events(interest >> 2);
  struct pollfd fds[3] =
  {
    { .fd = uart_events ? uart : -1, .events = uart_events },
    { .fd = tun_events ? tun : -1, .events = tun_events },
    { .fd = stop, .events = POLLIN }
  };
  int ready = poll(fds, 3, ms);
  if (ready <= 0)
    {
      return ready;
    }
  return ready_events(fds[0].revents, interest) |
         (ready_events(fds[1].revents, interest >> 2) << 2);
}

int cellular_tun(int fd, char name[IFNAMSIZ])
{
  struct ifreq req = { .ifr_flags = IFF_TUN };
  int ret = ioctl(fd, TUNSETIFF, (unsigned long)(uintptr_t)&req);
  if (ret == 0)
    {
      memcpy(name, req.ifr_name, IFNAMSIZ);
    }
  return ret;
}

int cellular_addr(const char *name, const uint8_t addr[4])
{
  struct in_addr value;
  memcpy(&value.s_addr, addr, 4);
  return netlib_set_ipv4addr(name, &value);
}

int cellular_gateway(const char *name, const uint8_t addr[4])
{
  struct in_addr value;
  memcpy(&value.s_addr, addr, 4);
  return netlib_set_dripv4addr(name, &value);
}

int cellular_mask(const char *name, const uint8_t addr[4])
{
  struct in_addr value;
  memcpy(&value.s_addr, addr, 4);
  return netlib_set_ipv4netmask(name, &value);
}

int cellular_up(const char *name)
{
  return netlib_ifup(name);
}
