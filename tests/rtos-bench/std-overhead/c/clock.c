/* SPDX-License-Identifier: MIT */
#include <time.h>

int main(void)
{
  struct timespec start, end, realtime;
  int passed = clock_gettime(CLOCK_MONOTONIC, &start) == 0
               && clock_gettime(CLOCK_REALTIME, &realtime) == 0
               && clock_gettime(CLOCK_MONOTONIC, &end) == 0
               && realtime.tv_sec >= 0
               && (end.tv_sec > start.tv_sec
                   || (end.tv_sec == start.tv_sec && end.tv_nsec >= start.tv_nsec));
  return !passed;
}
