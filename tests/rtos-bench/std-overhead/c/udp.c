/* SPDX-License-Identifier: MIT */
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <stdbool.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <unistd.h>
#include "observe.h"

int main(void)
{
  observe(Before);
  int receiver = socket(AF_INET, SOCK_DGRAM, 0);
  int sender = socket(AF_INET, SOCK_DGRAM, 0);
  struct sockaddr_in address = {.sin_family = AF_INET, .sin_port = htons(32021),
                               .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
  struct sockaddr_in local = address;
  local.sin_port = 0;
  char packet[16];
  bool passed = false;
  if (receiver >= 0 && sender >= 0
      && fcntl(receiver, F_SETFD, FD_CLOEXEC) == 0
      && fcntl(sender, F_SETFD, FD_CLOEXEC) == 0
      && bind(receiver, (struct sockaddr *)&address, sizeof(address)) == 0
      && bind(sender, (struct sockaddr *)&local, sizeof(local)) == 0)
    {
      observe(Live);
      int nonblocking = 1;
      bool empty = ioctl(receiver, FIONBIO, &nonblocking) == 0
                   && recv(receiver, packet, sizeof(packet), 0) < 0
                   && (errno == EAGAIN || errno == EWOULDBLOCK);
      nonblocking = 0;
      passed = empty && ioctl(receiver, FIONBIO, &nonblocking) == 0
               && sendto(sender, "sensor=42!", 10, 0,
                         (struct sockaddr *)&address, sizeof(address)) == 10
               && recv(receiver, packet, sizeof(packet), 0) == 10
               && memcmp(packet, "sensor=42!", 10) == 0;
    }

  if (sender >= 0)
    {
      passed = close(sender) == 0 && passed;
    }

  if (receiver >= 0)
    {
      passed = close(receiver) == 0 && passed;
    }

  observe(After);
  return !passed;
}
