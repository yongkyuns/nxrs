/* SPDX-License-Identifier: MIT
 * Native timer structure and callback ABI translation.
 */
#include <nuttx/config.h>
#include <nuttx/clock.h>
#include <errno.h>
#include <signal.h>
#include <stddef.h>
#include <stdint.h>
#include <time.h>

#if !defined(CONFIG_BUILD_FLAT) || !defined(CONFIG_SIG_EVTHREAD) || \
    !defined(CONFIG_SCHED_LPWORK) || defined(CONFIG_SIG_EVTHREAD_HPWORK) || \
    CONFIG_SCHED_LPNTHREADS != 1 || defined(CONFIG_DISABLE_POSIX_TIMERS) || \
    defined(CONFIG_SMP)
#  error "Timer HAL requires single-core flat POSIX timers and one LPWORK callback worker"
#endif

_Static_assert(sizeof(union sigval) == sizeof(void *),
               "Unexpected native signal value size");
_Static_assert(_Alignof(union sigval) == _Alignof(void *),
               "Unexpected native signal value alignment");

int timer_create_callback(void *context, sigev_notify_function_t callback,
                          timer_t *handle)
{
  struct sigevent event = {0};
  event.sigev_notify = SIGEV_THREAD;
  event.sigev_value.sival_ptr = context;
  event.sigev_notify_function = callback;
  return timer_create(CLOCK_MONOTONIC, &event, handle) < 0 ? errno : 0;
}

int timer_configure(timer_t handle, int32_t delay_ms, int32_t repeat_ms)
{
  /* The watchdog deadline must fit a signed half-range of 32-bit ticks. */
  if ((uint64_t)delay_ms * 1000 > (uint64_t)INT32_MAX * USEC_PER_TICK ||
      (uint64_t)repeat_ms * 1000 > (uint64_t)INT32_MAX * USEC_PER_TICK)
    {
      return EINVAL;
    }

  struct itimerspec value = {
    .it_value = {delay_ms / 1000, (delay_ms % 1000) * 1000000},
    .it_interval = {repeat_ms / 1000, (repeat_ms % 1000) * 1000000}
  };
  return timer_settime(handle, 0, &value, NULL) < 0 ? errno : 0;
}

int timer_destroy(timer_t handle)
{
  int result = timer_delete(handle);
  return result == 0 ? 0 : (result < 0 ? errno : EBUSY);
}
