/* SPDX-License-Identifier: MIT */
/* Host test for the actual POSIX SIM allocator extracted from NuttX. */
#define _POSIX_C_SOURCE 200809L
#include <assert.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <sys/mman.h>
#include <sys/stat.h>
#ifndef __APPLE__
#include <sys/file.h>
#endif
#include <sys/wait.h>
#include <unistd.h>

#define host_uninterruptible(call, ...) call(__VA_ARGS__)
#include "sim-shmem-allocator.h"

int main(void)
{
  char name[30];
  const size_t size = 197072; /* SIM RPTUN table, deliberately not page aligned. */
  snprintf(name, sizeof(name), "/nxrs-sim-%ld", (long)getpid());
  int fd = shm_open(name, O_RDWR | O_CREAT | O_EXCL, 0600);
  assert(fd >= 0);
  close(fd);
  uint8_t *first = host_allocshmem(name, size);
  assert(first != NULL);
  first[0] = 17;
  pid_t child = fork();
  assert(child >= 0);
  if (child == 0)
    {
      uint8_t *second = host_allocshmem(name, size);
      if (second == NULL || second[0] != 17) _exit(1);
      second[0] = 29;
      munmap(second, size);
      _exit(0);
    }
  int status;
  assert(waitpid(child, &status, 0) == child);
  assert(WIFEXITED(status) && WEXITSTATUS(status) == 0 && first[0] == 29);
  assert(host_allocshmem(name, size * 2) == NULL);
  assert(first[0] == 29);
  assert(munmap(first, size) == 0);
  assert(shm_unlink(name) == 0);

  /* Two openers request distinct extents concurrently on a new object. */
  fd = shm_open(name, O_RDWR | O_CREAT | O_EXCL, 0600);
  assert(fd >= 0);
  close(fd);
  int gate[2];
  assert(pipe(gate) == 0);
  child = fork();
  assert(child >= 0);
  if (child == 0)
    {
      char ready;
      close(gate[1]);
      if (read(gate[0], &ready, 1) != 1) _exit(2);
      uint8_t *mapping = host_allocshmem(name, size);
      if (mapping == NULL) _exit(1);
      munmap(mapping, size);
      _exit(0);
    }
  close(gate[0]);
  assert(write(gate[1], "x", 1) == 1);
  close(gate[1]);
  uint8_t *mapping = host_allocshmem(name, size * 2);
  assert(waitpid(child, &status, 0) == child);
  if (mapping != NULL) munmap(mapping, size * 2);
  assert(shm_unlink(name) == 0);
  assert(WIFEXITED(status) && WEXITSTATUS(status) <= 1);
  assert((mapping != NULL) != (WEXITSTATUS(status) == 0));
  return 0;
}
