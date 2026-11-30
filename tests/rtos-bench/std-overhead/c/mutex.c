/* SPDX-License-Identifier: MIT */
#include <pthread.h>

int main(void)
{
  pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
  volatile int value = 41;
  if (pthread_mutex_lock(&lock) != 0)
    {
      return 1;
    }

  value++;
  int released = pthread_mutex_unlock(&lock) == 0;
  int destroyed = pthread_mutex_destroy(&lock) == 0;
  return !(released && destroyed && value == 42);
}
