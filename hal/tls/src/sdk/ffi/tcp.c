/* Native socket address and poll descriptor layouts absent from Rust std. */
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
