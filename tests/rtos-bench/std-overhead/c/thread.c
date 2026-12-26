/* SPDX-License-Identifier: MIT */
#include <pthread.h>
#include <stdint.h>
#include "observe.h"

static void *worker(void *arg)
{
  return arg;
}

int main(void)
{
  observe(Before);
  pthread_attr_t attr;
  if (pthread_attr_init(&attr) != 0)
    {
      return 1;
    }

  pthread_t task;
  int started = pthread_attr_setstacksize(&attr, 4096) == 0
                && pthread_create(&task, &attr, worker, (void *)(uintptr_t)42) == 0;
  pthread_attr_destroy(&attr);
  void *value;
  int passed = started && pthread_join(task, &value) == 0 && (uintptr_t)value == 42;
  observe(After);
  return !passed;
}
