/* SPDX-License-Identifier: MIT */
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <stdbool.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>
#include "observe.h"

static bool transfer(int fd, char *bytes, size_t length, bool writing)
{
  while (length)
    {
      ssize_t count = writing ? send(fd, bytes, length, 0)
                              : recv(fd, bytes, length, 0);
      if (count < 0 && errno == EINTR)
        {
          continue;
        }

      if (count <= 0)
        {
          return false;
        }

      bytes += count;
      length -= count;
    }
  return true;
}

int main(void)
{
  observe(Before);
  int listener = socket(AF_INET, SOCK_STREAM, 0);
  int sender = socket(AF_INET, SOCK_STREAM, 0);
  int receiver = -1;
  struct sockaddr_in address = {.sin_family = AF_INET, .sin_port = htons(32022),
                               .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
  struct sockaddr_in peer;
  socklen_t peer_size = sizeof(peer);
  int reuse = 1;
  bool passed = false;
  if (listener >= 0 && sender >= 0
      && fcntl(listener, F_SETFD, FD_CLOEXEC) == 0
      && fcntl(sender, F_SETFD, FD_CLOEXEC) == 0
      && setsockopt(listener, SOL_SOCKET, SO_REUSEADDR, &reuse, sizeof(reuse)) == 0
      && bind(listener, (struct sockaddr *)&address, sizeof(address)) == 0
      && listen(listener, SOMAXCONN) == 0
      && connect(sender, (struct sockaddr *)&address, sizeof(address)) == 0)
    {
      receiver = accept(listener, (struct sockaddr *)&peer, &peer_size);
      if (receiver >= 0 && fcntl(receiver, F_SETFD, FD_CLOEXEC) == 0)
        {
          observe(Live);
          char expected[] = "sensor=42!";
          char bytes[10];
          char next;
          passed = transfer(sender, expected, sizeof(bytes), true)
                   && shutdown(sender, SHUT_WR) == 0
                   && transfer(receiver, bytes, sizeof(bytes), false)
                   && memcmp(bytes, expected, sizeof(bytes)) == 0
                   && recv(receiver, &next, 1, 0) == 0
                   && peer.sin_family == AF_INET
                   && (ntohl(peer.sin_addr.s_addr) >> 24) == 127;
        }
    }

  if (receiver >= 0)
    {
      passed = close(receiver) == 0 && passed;
    }

  if (sender >= 0)
    {
      passed = close(sender) == 0 && passed;
    }

  if (listener >= 0)
    {
      passed = close(listener) == 0 && passed;
    }

  observe(After);
  return !passed;
}
