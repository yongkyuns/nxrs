/* SPDX-License-Identifier: MIT */
#include <errno.h>
#include <fcntl.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#include "observe.h"

/* This control accepts regular files whose length is stable during the read. */
static char *read_regular(const char *path, size_t *len)
{
  int fd = open(path, O_RDONLY);
  if (fd < 0)
    {
      return NULL;
    }

  struct stat status;
  char *bytes = NULL;
  if (fstat(fd, &status) == 0 && S_ISREG(status.st_mode)
      && status.st_size > 0)
    {
      *len = status.st_size;
      bytes = malloc(*len);
      size_t total = 0;
      while (bytes && total < *len)
        {
          ssize_t count = read(fd, bytes + total, *len - total);
          if (count < 0 && errno == EINTR)
            {
              continue;
            }

          if (count <= 0)
            {
              free(bytes);
              bytes = NULL;
              break;
            }

          total += count;
        }
    }

  close(fd);
  return bytes;
}

int main(void)
{
  observe(Before);
  size_t len;
  char *bytes = read_regular("/tmp/std-input", &len);
  if (!bytes)
    {
      return 1;
    }

  observe(Live);
  int read_ok = len == 11 && memcmp(bytes, "sensor=42!\n", 11) == 0;
  free(bytes);
  char *missing = read_regular("/tmp/std-absent", &len);
  int absent = !missing && errno == ENOENT;
  free(missing);
  observe(After);
  return !(read_ok && absent);
}
