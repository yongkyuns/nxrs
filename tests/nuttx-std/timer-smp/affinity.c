/* Test-only native helpers: force different owner and callback CPUs. */
#include <nuttx/config.h>
#include <nuttx/atomic.h>
#include <nuttx/signal.h>
#include <sched.h>
#include <stdint.h>
#include <signal.h>
#include <unistd.h>

#ifndef CONFIG_SMP
#  error "The notification qualification requires SMP"
#endif

int timer_test_pin_cpu(unsigned int cpu)
{
  cpu_set_t set;
  CPU_ZERO(&set);
  CPU_SET(cpu, &set);
  return sched_setaffinity(0, sizeof(set), &set) == 0 ? sched_getcpu() : -1;
}

static atomic_t callbacks;
static atomic_t mismatches;
static atomic_t wrong_cpu;

static void check_value(union sigval value, int expected)
{
  if (value.sival_int != expected)
    {
      atomic_add(&mismatches, 1);
    }

  if (sched_getcpu() != 1)
    {
      atomic_add(&wrong_cpu, 1);
    }

  atomic_add(&callbacks, 1);
}

static void first_callback(union sigval value)
{
  check_value(value, 1);
}

static void second_callback(union sigval value)
{
  check_value(value, 2);
}

/* Exercise the generic SIGEV_THREAD path with changing callback/value
 * pairs while the shared LPWORK thread runs on the other core.
 */
int timer_test_notification_pairs(uint32_t counts[3])
{
  struct sigwork_s work = {0};
  struct sigevent event = {0};
  int ret = 0;

  if (sched_getcpu() != 0)
    {
      return -1;
    }

  atomic_set(&callbacks, 0);
  atomic_set(&mismatches, 0);
  atomic_set(&wrong_cpu, 0);
  event.sigev_notify = SIGEV_THREAD;

  for (int i = 0; i < 20000; i++)
    {
      event.sigev_value.sival_int = (i & 1) ? 2 : 1;
      event.sigev_notify_function = (i & 1) ? second_callback : first_callback;
      ret = nxsig_notification(getpid(), &event, SI_TIMER, &work);
      if (ret < 0)
        {
          break;
        }

      if (i % 1000 == 999)
        {
          usleep(1000);
        }
    }

  nxsig_cancel_notification(&work);
  counts[0] = atomic_read(&callbacks);
  counts[1] = atomic_read(&mismatches);
  counts[2] = atomic_read(&wrong_cpu);
  return ret;
}
