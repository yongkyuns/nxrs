/* Test-only TUN controls; Rust owns descriptors, packets and wait policy. */
#include <nuttx/config.h>
#include <errno.h>
#include <fcntl.h>
#include <net/if.h>
#include <netinet/in.h>
#include <netutils/netlib.h>
#include <nuttx/net/tun.h>
#include <poll.h>
#include <stdint.h>
#include <string.h>
#include <sys/ioctl.h>

int udp_progress_tun(int fd, const uint8_t address[4], const uint8_t peer[4])
{
  struct ifreq request = { .ifr_flags = IFF_TUN };
  struct in_addr value;

  if (fcntl(fd, F_SETFL, O_NONBLOCK) < 0 ||
      ioctl(fd, TUNSETIFF, (unsigned long)(uintptr_t)&request) < 0)
    {
      return -1;
    }

  memcpy(&value.s_addr, address, 4);
  if (netlib_set_ipv4addr(request.ifr_name, &value) < 0)
    {
      return -1;
    }

  memcpy(&value.s_addr, peer, 4);
  if (netlib_set_dripv4addr(request.ifr_name, &value) < 0)
    {
      return -1;
    }

  memset(&value.s_addr, 0xff, 4);
  if (netlib_set_ipv4netmask(request.ifr_name, &value) < 0)
    {
      return -1;
    }

  return netlib_ifup(request.ifr_name);
}

int udp_progress_readable(int fd)
{
  struct pollfd event = { .fd = fd, .events = POLLIN };
  int result = poll(&event, 1, 0);
  if (result < 0)
    {
      return result;
    }

  if ((event.revents & (POLLERR | POLLHUP | POLLNVAL)) != 0)
    {
      errno = EIO;
      return -1;
    }

  return (event.revents & POLLIN) != 0;
}
