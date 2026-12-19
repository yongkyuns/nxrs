/* Native socket address and poll descriptor layouts absent from Rust std. */
#if defined(__linux__) && !defined(_DEFAULT_SOURCE)
/* glibc hides SO_BINDTODEVICE and IFNAMSIZ in strict C11 mode. */
#  define _DEFAULT_SOURCE
#endif
#include <errno.h>
#include <stdint.h>
#ifdef __APPLE__
#  include <fcntl.h>
#endif
#ifdef __NuttX__
#  include <nuttx/config.h>
#endif

#if !defined(__NuttX__) || defined(CONFIG_NET_TCP)
#  include <netinet/in.h>
#  include <net/if.h>
#  include <string.h>
#  include <poll.h>
#  include <sys/socket.h>
#endif

int tls_tcp_socket(void)
{
#if !defined(__NuttX__) || defined(CONFIG_NET_TCP)
  int type = SOCK_STREAM;
#ifdef SOCK_CLOEXEC
  type |= SOCK_CLOEXEC;
#endif
  int fd = socket(AF_INET, type, IPPROTO_TCP);
  return fd < 0 ? -errno : fd;
#else
  return -EAFNOSUPPORT;
#endif
}

/* Select the interface before sending any SYN. NuttX TCP installs the
 * device during bind(), so an explicit wildcard bind is required after
 * SO_BINDTODEVICE. The connected stack then selects the address of that
 * device. Linux and macOS honor their native interface socket options. */
int tls_tcp_bind_interface(int fd, uint32_t index)
{
#if defined(__APPLE__)
  if (setsockopt(fd, IPPROTO_IP, IP_BOUND_IF, &index, sizeof(index)) < 0)
    {
      return -errno;
    }
  return 0;
#elif defined(__linux__) || (defined(__NuttX__) && defined(CONFIG_NET_TCP) && defined(CONFIG_NET_BINDTODEVICE))
  char name[IFNAMSIZ];
  if (if_indextoname(index, name) == NULL)
    {
      return errno != 0 ? -errno : -ENODEV;
    }
  if (setsockopt(fd, SOL_SOCKET, SO_BINDTODEVICE, name, strlen(name) + 1) < 0)
    {
      return -errno;
    }
#ifdef __NuttX__
  struct sockaddr_in local = {0};
  local.sin_family = AF_INET;
  if (bind(fd, (const struct sockaddr *)&local, sizeof(local)) < 0)
    {
      return -errno;
    }
#endif
  return 0;
#else
  (void)fd;
  (void)index;
  return -ENOTSUP;
#endif
}

int tls_tcp_connect(int fd, uint32_t address, uint16_t port)
{
#if !defined(__NuttX__) || defined(CONFIG_NET_TCP)
  struct sockaddr_in peer = {0};
  peer.sin_family = AF_INET;
#ifdef __APPLE__
  peer.sin_len = sizeof(peer);
  /* Match the descriptor flags that std sets for its own macOS sockets. */
  int enabled = 1;
  if (fcntl(fd, F_SETFD, FD_CLOEXEC) < 0 ||
      setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &enabled, sizeof(enabled)) < 0)
    {
      return -errno;
    }
#endif
  peer.sin_addr.s_addr = htonl(address);
  peer.sin_port = htons(port);
  int result = connect(fd, (const struct sockaddr *)&peer, sizeof(peer));
  return result < 0 && errno != EINPROGRESS ? -errno : 0;
#else
  (void)fd;
  (void)address;
  (void)port;
  return -EAFNOSUPPORT;
#endif
}

int tls_tcp_writable(int fd)
{
#if !defined(__NuttX__) || defined(CONFIG_NET_TCP)
  struct pollfd descriptor = {.fd = fd, .events = POLLOUT};
  int result = poll(&descriptor, 1, 0);
  return result < 0 ? -errno : result;
#else
  (void)fd;
  return -EAFNOSUPPORT;
#endif
}
