/* SPDX-License-Identifier: MIT */
#include <errno.h>
#include <fcntl.h>
#include <string.h>
#include <unistd.h>
#include "observe.h"

int main(void)
{
  observe(Before);
  int fd = open("/tmp/std-input", O_RDONLY);
  if (fd < 0)
    {
      return 1;
    }

  observe(Live);
  char bytes[11];
  size_t total = 0;
  while (total < sizeof(bytes))
    {
      ssize_t count = read(fd, bytes + total, sizeof(bytes) - total);
      if (count < 0 && errno == EINTR)
        {
          continue;
        }

      if (count <= 0)
        {
          break;
        }

      total += count;
    }

  char next;
  int read_ok = total == sizeof(bytes)
                && memcmp(bytes, "sensor=42!\n", 11) == 0
                && read(fd, &next, 1) == 0;
  int closed = close(fd) == 0;
  int missing = open("/tmp/std-absent", O_RDONLY);
  int absent = missing < 0 && errno == ENOENT;
  if (missing >= 0)
    {
      close(missing);
    }

  observe(After);
  return !(read_ok && closed && absent);
}
