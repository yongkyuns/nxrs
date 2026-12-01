/* SPDX-License-Identifier: MIT */
#include <errno.h>
#include <fcntl.h>
#include <stdbool.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include "observe.h"

#define RECORD "/tmp/std-record"
#define STAGING "/tmp/std-record.part"

static bool transfer(int fd, char *bytes, size_t length, bool writing)
{
  while (length)
    {
      ssize_t count = writing ? write(fd, bytes, length) : read(fd, bytes, length);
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

static int publish(const char *path, char bytes[12])
{
  int fd = open(STAGING, O_WRONLY | O_CREAT | O_EXCL, 0666);
  if (fd < 0)
    {
      return -1;
    }

  int status = transfer(fd, bytes, 11, true) ? fsync(fd) : -1;
  if (close(fd) != 0)
    {
      status = -1;
    }

  if (status == 0)
    {
      status = rename(STAGING, path);
    }

  if (status != 0)
    {
      unlink(STAGING);
    }

  return status;
}

static bool matches_record(const char *expected)
{
  int fd = open(RECORD, O_RDONLY);
  if (fd < 0)
    {
      return false;
    }

  char bytes[11];
  char next;
  bool passed = transfer(fd, bytes, sizeof(bytes), false)
                && memcmp(bytes, expected, sizeof(bytes)) == 0
                && read(fd, &next, 1) == 0;
  return close(fd) == 0 && passed;
}

int main(void)
{
  char replacement[] = "sensor=73!\n";
  if (publish("/tmp/std-directory", replacement) == 0
      || !matches_record("sensor=42!\n"))
    {
      return 1;
    }

  int temp = open(STAGING, O_RDONLY);
  if (temp >= 0)
    {
      close(temp);
      return 1;
    }

  if (errno != ENOENT)
    {
      return 1;
    }

  observe(Before);
  for (int cycle = 0; cycle < 3; ++cycle)
    {
      if (publish(RECORD, replacement) != 0 || !matches_record(replacement))
        {
          return 1;
        }
      observe(After);
    }
  return 0;
}
