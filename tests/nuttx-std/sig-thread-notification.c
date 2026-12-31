/* Deterministically interleave the two notification field assignments with
 * the actual NuttX worker function. The host mutex models the IRQ-safe lock;
 * no timing-dependent race or unsynchronized host access is required.
 */
#include <assert.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdio.h>

#define FAR
#define DEBUGASSERT assert
#define SIG_EVTHREAD_WORK 0
#define sigval test_sigval
#define sigevent test_sigevent

union sigval
{
  int sival_int;
};

typedef void (*sigev_notify_function_t)(union sigval);
typedef pthread_mutex_t spinlock_t;
typedef int irqstate_t;

struct sigwork_s
{
  int work;
  union sigval value;
  sigev_notify_function_t func;
};

struct sigevent
{
  union sigval sigev_value;
  sigev_notify_function_t sigev_notify_function;
};

static spinlock_t g_sigwork_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_mutex_t gate = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t changed = PTHREAD_COND_INITIALIZER;
static bool midpoint;
static bool reader_attempted;
static _Thread_local bool reader_thread;
static int mismatches;

static void reader_ready(void)
{
  pthread_mutex_lock(&gate);
  reader_attempted = true;
  pthread_cond_broadcast(&changed);
  pthread_mutex_unlock(&gate);
}

static irqstate_t spin_lock_irqsave(spinlock_t *lock)
{
  if (reader_thread)
    {
      reader_ready();
    }

  assert(pthread_mutex_lock(lock) == 0);
  return 0;
}

static void spin_unlock_irqrestore(spinlock_t *lock, irqstate_t flags)
{
  (void)flags;
  assert(pthread_mutex_unlock(lock) == 0);
}

static void test_midpoint(void)
{
  pthread_mutex_lock(&gate);
  midpoint = true;
  pthread_cond_broadcast(&changed);
  while (!reader_attempted)
    {
      pthread_cond_wait(&changed, &gate);
    }

  pthread_mutex_unlock(&gate);
}

static int work_queue(int queue, int *work, void (*callback)(void *),
                      void *arg, int delay)
{
  /* The test explicitly schedules the previous worker at the midpoint. */
  (void)queue;
  (void)work;
  (void)callback;
  (void)arg;
  (void)delay;
  return 0;
}

#include "notification-model.h"

static void check_callback(union sigval value, int expected)
{
  /* The native callback must execute outside the notification lock. */
  assert(pthread_mutex_trylock(&g_sigwork_lock) == 0);
  pthread_mutex_unlock(&g_sigwork_lock);
  mismatches += value.sival_int != expected;
  reader_ready();
}

static void callback_one(union sigval value)
{
  check_callback(value, 1);
}

static void callback_two(union sigval value)
{
  check_callback(value, 2);
}

static void *reader(void *argument)
{
  reader_thread = true;
  pthread_mutex_lock(&gate);
  while (!midpoint)
    {
      pthread_cond_wait(&changed, &gate);
    }

  pthread_mutex_unlock(&gate);
  nxsig_notification_worker(argument);
  return NULL;
}

int main(void)
{
  struct sigwork_s work = {.value.sival_int = 1, .func = callback_one};
  struct sigevent event = {.sigev_value.sival_int = 2,
                           .sigev_notify_function = callback_two};
  pthread_t worker;

  assert(pthread_create(&worker, NULL, reader, &work) == 0);
  assert(notify(&work, &event) == 0);
  assert(pthread_join(worker, NULL) == 0);
  printf("notification pair mismatches=%d\n", mismatches);
  return mismatches != 0;
}
