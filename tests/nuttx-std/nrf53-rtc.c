/* Exercise the actual native Nordic tickless timer against a 24-bit RTC.
 * The model controls register timing, sticky events and NVIC delivery.
 * This checks deadlines and ownership, not measured RTC/IRQ latency.
 */
#include <assert.h>
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

#define OK 0
#define ASSERT(x) assert(x)
#define NSEC_PER_SEC 1000000000ll
#define CONFIG_NRF53_SYSTIMER_RTC_INSTANCE 0
#define NRF53_IRQ_RTC0 36
#define RTC_COUNTER_MASK 0x00ffffffu
#define WRAP (1ull << 24)
#define RATE 32768ull
#define NRF53_RTC_EVT_COMPARE0 0
#define NRF53_RTC_EVT_OVRFLW 5

typedef unsigned irqstate_t;
struct nrf53_rtc_dev_s { int unused; };
static struct nrf53_rtc_dev_s rtc;
static unsigned critical, fired, reads, writes;
static uint64_t ticks;
static uint32_t compare;
static bool compare_event, overflow_event, compare_enabled, overflow_enabled;
static bool pending, in_irq;
static uint32_t advance_after_read, advance_on_unlock, write_delay;
static int (*handler)(int, void *, void *);

static void advance(uint64_t delta)
{
  uint64_t target = (ticks & ~(WRAP - 1)) + compare;
  if (target <= ticks) target += WRAP;
  if (target <= ticks + delta) compare_event = true;
  if (ticks / WRAP != (ticks + delta) / WRAP) overflow_event = true;
  ticks += delta;
  pending |= (compare_enabled && compare_event) || (overflow_enabled && overflow_event);
}

static void service_irq(void)
{
  assert(!critical && !in_irq && pending && handler != NULL);
  pending = false;
  in_irq = true;
  assert(handler(NRF53_IRQ_RTC0, NULL, NULL) == 0);
  in_irq = false;
  pending |= (compare_enabled && compare_event) || (overflow_enabled && overflow_event);
}

static irqstate_t enter_critical_section(void) { return critical++; }
static void leave_critical_section(irqstate_t old)
{
  assert(critical == old + 1);
  critical--;
  if (!critical && advance_on_unlock)
    {
      uint32_t delta = advance_on_unlock;
      advance_on_unlock = 0;
      advance(delta);
      if (pending) service_irq();
    }
}

static void up_trigger_irq(int irq, unsigned cpuset)
{ assert(irq == NRF53_IRQ_RTC0 && cpuset == 0 && critical); pending = true; }
static void nxsched_process_timer(void) { fired++; }
static struct nrf53_rtc_dev_s *nrf53_rtc_init(int instance)
{ assert(instance == 0); return &rtc; }
static void getcounter(struct nrf53_rtc_dev_s *dev, uint32_t *counter)
{
  assert(dev == &rtc && ++reads < 20);
  *counter = ticks & RTC_COUNTER_MASK;
  if (advance_after_read)
    {
      uint32_t delta = advance_after_read;
      advance_after_read = 0;
      advance(delta);
    }
}
static void setcc(uint32_t base, unsigned channel, uint32_t value)
{
  assert(base == 0x50014000 && channel == 0 && value <= RTC_COUNTER_MASK && ++writes < 5);
  advance(write_delay);
  write_delay = 0;
  compare = value;
}
static bool checkint(struct nrf53_rtc_dev_s *dev, unsigned event)
{ assert(dev == &rtc); return event == NRF53_RTC_EVT_OVRFLW ? overflow_event : compare_event; }
static void ackint(struct nrf53_rtc_dev_s *dev, unsigned event)
{
  assert(dev == &rtc);
  if (event == NRF53_RTC_EVT_OVRFLW) overflow_event = false;
  else compare_event = false;
}
static void enableint(struct nrf53_rtc_dev_s *dev, unsigned event)
{
  assert(dev == &rtc);
  if (event == NRF53_RTC_EVT_OVRFLW) overflow_enabled = true;
  else compare_enabled = true;
  pending |= (compare_enabled && compare_event) || (overflow_enabled && overflow_event);
}
static void disableint(struct nrf53_rtc_dev_s *dev, unsigned event)
{
  assert(dev == &rtc);
  if (event == NRF53_RTC_EVT_OVRFLW) overflow_enabled = false;
  else compare_enabled = false;
}
#define NRF53_RTC_GETCOUNTER(d, c) getcounter(d, c)
#define NRF53_RTC_GETBASE(d) ((void)(d), 0x50014000)
#define NRF53_RTC_SETCC_REG(base, ch, cc) setcc(base, ch, cc)
#define NRF53_RTC_CHECKINT(d, s) checkint(d, s)
#define NRF53_RTC_ACKINT(d, s) ackint(d, s)
#define NRF53_RTC_ENABLEINT(d, s) enableint(d, s)
#define NRF53_RTC_DISABLEINT(d, s) disableint(d, s)
#define NRF53_RTC_SETPRE(d, pre) assert((d) == &rtc && (pre) == 0)
#define NRF53_RTC_SETISR(d, h, arg) do { assert((d) == &rtc && (arg) == NULL); handler = (h); } while (0)
#define NRF53_RTC_CLEAR(d) do { assert((d) == &rtc); ticks = 0; } while (0)
#define NRF53_RTC_START(d) assert((d) == &rtc)

#include "nrf53-rtc-implementation.h"

static void reset(void)
{
  critical = fired = reads = writes = 0;
  ticks = compare = 0;
  compare_event = overflow_event = compare_enabled = overflow_enabled = false;
  pending = in_irq = false;
  advance_after_read = advance_on_unlock = write_delay = 0;
  handler = NULL;
  up_timer_initialize();
  assert(fired == 1 && overflow_enabled && !compare_enabled);
  fired = 0;
}

static void check_time(uint64_t expected)
{
  struct timespec ts;
  reads = 0;
  assert(up_timer_gettime(&ts) == 0 && reads <= 2);
  assert((uint64_t)ts.tv_sec == expected / RATE);
  assert((uint64_t)ts.tv_nsec == ((expected % RATE) * 1000000000ull) / RATE);
}

static void alarm_at(uint64_t target)
{
  struct timespec ts = { .tv_sec = target / RATE,
                         .tv_nsec = ((target % RATE) * 1000000000ull) / RATE };
  reads = writes = 0;
  assert(up_alarm_start(&ts) == 0);
  assert(reads <= 4 && writes <= 1 && !critical);
}

static void wrap_read_and_cancel(void)
{
  struct timespec ts;
  reset();
  advance(WRAP - 1);
  check_time(WRAP - 1);
  advance_after_read = 1;
  check_time(WRAP);              /* Wrap between counter and event reads. */
  check_time(WRAP);              /* Pending IRQ still has not run. */
  service_irq();
  check_time(WRAP);              /* Acknowledging must not count twice. */
  advance(WRAP - 1);
  advance_on_unlock = 1;        /* ISR immediately after cancel snapshot. */
  reads = 0;
  assert(up_alarm_cancel(&ts) == 0);
  assert(ts.tv_sec == 1023 && ts.tv_nsec == 999969482);
  check_time(2 * WRAP);
  assert(up_alarm_cancel(NULL) == 0 && fired == 0);
}

static void long_and_wrapped_alarms(void)
{
  reset();
  uint64_t target = 400 * RATE + RATE / 8;
  alarm_at(target);              /* Old /31 approximation was early. */
  assert(compare_enabled && compare == target && fired == 0);
  advance(target - 1);
  assert(!pending);
  advance(1); service_irq();
  assert(fired == 1 && !compare_enabled);

  reset();
  target = 4300 * RATE + 1;      /* Duration exceeds u32 microseconds. */
  alarm_at(target);
  assert(!compare_enabled);
  for (unsigned i = 0; i < 8; i++)
    {
      reads = writes = 0;
      advance(WRAP); service_irq();
      assert(fired == 0 && reads <= 4 && writes <= 1);
    }
  assert(compare_enabled && compare == (target & RTC_COUNTER_MASK));
  advance(target - ticks - 1);
  assert(!pending);
  advance(1); service_irq();
  assert(fired == 1);

  reset();
  advance(WRAP - 2);
  alarm_at(WRAP + 1);            /* CC legitimately wraps to one. */
  assert(compare == 1 && compare_enabled);
  advance(2); service_irq();     /* Overflow must preserve armed compare. */
  assert(fired == 0 && compare == 1 && compare_enabled);
  advance(1); service_irq();
  assert(fired == 1 && !compare_enabled);
}

static void near_past_and_stale_events(void)
{
  reset();
  advance(100);
  alarm_at(99);                 /* No recursive scheduler call. */
  assert(pending && fired == 0);
  service_irq();
  assert(fired == 1);
  alarm_at(101);                /* N+1 cannot guarantee compare. */
  assert(compare == 103 && compare_enabled);
  advance(2);
  assert(!pending);
  advance(1); service_irq();
  assert(fired == 2);

  alarm_at(120);
  compare_event = pending = true; /* Old compare may be delivered late. */
  alarm_at(180);
  service_irq();
  assert(fired == 2 && compare == 180 && compare_enabled);
  compare_event = pending = true; /* Previous CC match after new CC write. */
  service_irq();
  assert(fired == 2 && compare == 180 && compare_enabled);
  struct timespec invalid = { .tv_sec = 0, .tv_nsec = NSEC_PER_SEC };
  assert(up_alarm_start(&invalid) == -EINVAL && compare == 180);
  assert(up_alarm_cancel(NULL) == 0);
  pending = true;
  service_irq();
  assert(fired == 2 && !compare_enabled);
}

static void missed_compare(void)
{
  reset();
  advance(10);
  write_delay = 5;               /* CC write misses the requested counter. */
  alarm_at(13);
  assert(pending && !compare_enabled && fired == 0);
  service_irq();
  assert(fired == 1 && !pending);

  reset();
  advance(10);
  write_delay = 2;               /* Only one tick remains, not guaranteed. */
  alarm_at(13);
  assert(pending && fired == 0 && !compare_enabled);
  service_irq();
  assert(fired == 0 && compare_enabled && compare == 15);
  advance(3); service_irq();
  assert(fired == 1);
}

int main(void)
{
  wrap_read_and_cancel();
  long_and_wrapped_alarms();
  near_past_and_stale_events();
  missed_compare();
  puts("Nordic RTC tickless absolute deadlines and overflow passed");
  return 0;
}
