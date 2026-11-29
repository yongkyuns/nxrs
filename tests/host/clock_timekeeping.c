/* Deterministic raw timer only; never calls or changes a host OS clock. */
#include "clock_timekeeping.h"
static uint64_t test_counter;
static uint64_t test_mask = UINT64_MAX;
static int test_error;
#ifdef CONFIG_ARCH_HAVE_HW_SYSTIME
static struct timespec test_time;
void clock_probe_test_time(int64_t seconds, long nanoseconds, int error)
{
  test_time.tv_sec = seconds;
  test_time.tv_nsec = nanoseconds;
  test_error = error;
}
int up_timer_gettime(struct timespec *time)
{
  if (test_error != 0)
    return -test_error;
  *time = test_time;
  return 0;
}
#endif
void clock_probe_test_timer(uint64_t counter, uint64_t mask, int error)
{
  test_counter = counter;
  test_mask = mask;
  test_error = error;
#ifdef CONFIG_ARCH_HAVE_HW_SYSTIME
  test_time.tv_sec = counter / NSEC_PER_SEC;
  test_time.tv_nsec = counter % NSEC_PER_SEC;
#endif
}
#ifndef WITNESS_NO_TICK_HOOKS
int up_timer_gettick(clock_t *counter)
{
  if (test_error != 0)
    return -test_error;
#ifdef CONFIG_ARCH_HAVE_HW_SYSTIME
  /* The post-0150 control sees only whole scheduler ticks. */
  *counter = (clock_t)(test_counter / NSEC_PER_TICK);
#else
  *counter = (clock_t)test_counter;
#endif
  return 0;
}
void up_timer_getmask(clock_t *mask)
{
  *mask = (clock_t)test_mask;
}
#endif
int clock_basetime(struct timespec *time)
{
  time->tv_sec = 0;
  time->tv_nsec = 0;
  return 0;
}
void clock_notifier_call_chain(int clockid, const struct timespec *time)
{
  (void)clockid;
  (void)time;
}

bool g_rtc_enabled = true;
static unsigned int rtc_writes;
unsigned int clock_probe_test_rtc_writes(void)
{
  return rtc_writes;
}
int up_rtc_settime(const struct timespec *time)
{
  (void)time;
  rtc_writes++;
  return 0;
}
void clock_systime_timespec(struct timespec *time)
{
#ifdef CONFIG_ARCH_HAVE_HW_SYSTIME
  *time = test_time;
#else
  uint64_t nanoseconds = (test_counter & test_mask) * NSEC_PER_TICK;
  time->tv_sec = nanoseconds / NSEC_PER_SEC;
  time->tv_nsec = nanoseconds % NSEC_PER_SEC;
#endif
}
