/* SPDX-License-Identifier: Apache-2.0 */
/* Matched NuttX C control for the event-driven Blinky tutorial. */
#include <fcntl.h>
#include <errno.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#include <unistd.h>
#include <sys/ioctl.h>
#include <nuttx/leds/userled.h>

#define TRANSITIONS 6
#define WORKER_STACK 4096

struct events_s
{
  pthread_mutex_t lock;
  pthread_cond_t ready;
  bool states[TRANSITIONS];
  unsigned int count;
  bool finished;
  int result;
};

static void *blink(void *context)
{
  struct events_s *events = context;
  userled_set_t supported;
  struct userled_s led = { .ul_led = 0 };
  struct timespec delay = { .tv_nsec = 500000000 };
  int fd = open("/dev/userleds", O_WRONLY);
  int result = EXIT_FAILURE;

  if (fd >= 0)
    {
      if (ioctl(fd, ULEDIOC_SUPPORTED, (unsigned long)&supported) == 0 &&
          (supported & 1))
        {
          result = EXIT_SUCCESS;
          for (unsigned int i = 0; i < TRANSITIONS; ++i)
            {
              led.ul_on = i % 2 == 0;
              if (ioctl(fd, ULEDIOC_SETLED, (unsigned long)&led) < 0)
                {
                  led.ul_on = false;
                  ioctl(fd, ULEDIOC_SETLED, (unsigned long)&led);
                  result = EXIT_FAILURE;
                  break;
                }

              pthread_mutex_lock(&events->lock);
              events->states[events->count++] = led.ul_on;
              pthread_cond_signal(&events->ready);
              pthread_mutex_unlock(&events->lock);
              nanosleep(&delay, NULL);
            }
        }
      close(fd);
    }

  pthread_mutex_lock(&events->lock);
  events->result = result;
  events->finished = true;
  pthread_cond_signal(&events->ready);
  pthread_mutex_unlock(&events->lock);
  return NULL;
}

int main(int argc, char **argv)
{
  struct events_s events = { .lock = PTHREAD_MUTEX_INITIALIZER };
  pthread_condattr_t condattr;
  pthread_attr_t attr;
  pthread_t worker;
  struct timespec deadline;
  unsigned int read = 0;

  int ret = pthread_condattr_init(&condattr);
  if (ret != 0)
    {
      return EXIT_FAILURE;
    }
  ret = pthread_condattr_setclock(&condattr, CLOCK_MONOTONIC);
  if (ret == 0)
    {
      ret = pthread_cond_init(&events.ready, &condattr);
    }
  pthread_condattr_destroy(&condattr);
  if (ret != 0)
    {
      return EXIT_FAILURE;
    }

  ret = pthread_attr_init(&attr);
  if (ret == 0)
    {
      ret = pthread_attr_setstacksize(&attr, WORKER_STACK);
      if (ret == 0)
        {
          ret = pthread_create(&worker, &attr, blink, &events);
        }
      pthread_attr_destroy(&attr);
    }
  if (ret != 0)
    {
      pthread_cond_destroy(&events.ready);
      pthread_mutex_destroy(&events.lock);
      return EXIT_FAILURE;
    }

  clock_gettime(CLOCK_MONOTONIC, &deadline);
  ++deadline.tv_sec;
  pthread_mutex_lock(&events.lock);
  while (read < events.count || !events.finished)
    {
      struct timespec now;
      clock_gettime(CLOCK_MONOTONIC, &now);
      if (now.tv_sec > deadline.tv_sec ||
          (now.tv_sec == deadline.tv_sec && now.tv_nsec >= deadline.tv_nsec))
        {
          deadline = now;
          ++deadline.tv_sec;
          pthread_mutex_unlock(&events.lock);
          puts("[INFO blinky] Timer");
          pthread_mutex_lock(&events.lock);
        }
      else if (read < events.count)
        {
          bool on = events.states[read++];
          pthread_mutex_unlock(&events.lock);
          puts(on ? "[INFO blinky] LED on" : "[INFO blinky] LED off");
          pthread_mutex_lock(&events.lock);
        }
      else
        {
          ret = pthread_cond_timedwait(&events.ready, &events.lock,
                                       &deadline);
          if (ret != 0 && ret != ETIMEDOUT)
            {
              break;
            }
        }
    }

  pthread_mutex_unlock(&events.lock);
  if (pthread_join(worker, NULL) != 0)
    {
      abort(); /* Do not release storage while the worker may still use it. */
    }
  pthread_cond_destroy(&events.ready);
  pthread_mutex_destroy(&events.lock);
  return ret == 0 || ret == ETIMEDOUT ? events.result : EXIT_FAILURE;
}
