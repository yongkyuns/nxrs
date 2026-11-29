/* Inject register observations only. No host system clock is changed. */
#include <stdio.h>
#include <stdlib.h>

static uint64_t counter, relatch;
static unsigned low_reads, valid_waits;

uint32_t getreg32(unsigned reg)
{
  switch (reg)
    {
      case SYSTIMER_UNIT0_OP_REG:
        if (valid_waits) { valid_waits--; return 0; }
        return SYSTIMER_TIMER_UNIT0_VALUE_VALID;
      case SYSTIMER_UNIT0_VALUE_LO_REG:
        low_reads++;
        return (uint32_t)counter;
      case SYSTIMER_UNIT0_VALUE_HI_REG:
        if (relatch) { counter = relatch; relatch = 0; }
        return (uint32_t)(counter >> 32);
      default:
        abort();
    }
}

void modifyreg32(unsigned reg, uint32_t clear, uint32_t set)
{
  /* Reading a clock may latch it, but may not reconfigure or reset it. */
  assert(reg == SYSTIMER_UNIT0_OP_REG && clear == 0);
  assert(set == SYSTIMER_TIMER_UNIT0_UPDATE);
}

void putreg32(uint32_t value, unsigned reg) { (void)value; (void)reg; abort(); }
int esp_setup_irq(int source, int priority, int trigger,
                  int (*handler)(int, void *, void *), void *arg)
{ (void)source; (void)priority; (void)trigger; (void)handler; (void)arg; abort(); }
void up_enable_irq(int irq) { (void)irq; abort(); }
void nxsched_process_timer(void) { abort(); }
int clock_basetime(struct timespec *value) { memset(value, 0, sizeof(*value)); return 0; }
void clock_notifier_call_chain(int id, const struct timespec *value) { (void)id; (void)value; }

static uint64_t nanoseconds(struct timespec value)
{
  assert(value.tv_sec >= 0 && value.tv_nsec >= 0 && value.tv_nsec < 1000000000);
  return (uint64_t)value.tv_sec * 1000000000 + value.tv_nsec;
}

static void time_read(uint64_t expected)
{
  struct timespec value;
  assert(up_timer_gettime(&value) == 0);
  assert(nanoseconds(value) == expected * 125 / 2);
}

int main(int argc, char **argv)
{
  assert(argc == 2);
  const uint64_t scale = 16 * (uint64_t)USEC_PER_TICK;
  if (!strcmp(argv[1], "range"))
    {
      const uint64_t counts[] = {0, 1, 15, 16, scale - 1, scale, scale + 1,
                                UINT32_MAX, UINT64_C(1) << 32,
                                (UINT64_C(1) << 52) - scale,
                                (UINT64_C(1) << 52) - 1};
      for (unsigned i = 0; i < sizeof(counts) / sizeof(counts[0]); i++)
        {
          counter = counts[i];
          time_read(counter);
#ifndef WITNESS_DISABLED
          clock_t ticks, mask;
          up_timer_getmask(&mask);
          assert((uint64_t)mask == UINT64_MAX);
          assert(up_timer_gettick(&ticks) == 0);
          assert((uint64_t)ticks == counter / scale);
#endif
        }
    }
  else if (!strcmp(argv[1], "relatch"))
    {
      counter = UINT32_MAX - 15;
      relatch = (UINT64_C(1) << 32) + 16;
      low_reads = 0;
      valid_waits = 2;
      time_read(relatch);
      assert(low_reads == 4 && valid_waits == 0 && relatch == 0);
#ifndef WITNESS_DISABLED
      counter = UINT32_MAX - 15;
      relatch = (UINT64_C(1) << 32) + 16;
      clock_t ticks;
      low_reads = 0;
      assert(up_timer_gettick(&ticks) == 0);
      assert((uint64_t)ticks == counter / scale && low_reads == 4);
#endif
    }
#ifndef WITNESS_DISABLED
  else if (!strcmp(argv[1], "discipline"))
    {
      /* At each hardware boundary, both observation and commit must consume
       * elapsed physical ticks, including when no scheduler ISR ran.
       */
      for (int sign = -1; sign <= 1; sign += 2)
        {
          counter = (UINT64_C(1) << 52) - 16000000 * 10;
          clock_t start;
          assert(up_timer_gettick(&start) == 0);
          struct timespec base = {.tv_sec = 1800000000, .tv_nsec = 999999999};
          clock_inittimekeeping(&base);
          struct timeval request = {.tv_sec = 0, .tv_usec = sign * 2000};
          assert(clock_probe_test_adjtime(&request, NULL) == 0);
          uint64_t previous = nanoseconds(base);
          for (unsigned i = 1; i <= 5000000 / USEC_PER_TICK; i++)
            {
              counter += scale;
              struct timespec value;
              clock_t ticks;
              assert(up_timer_gettick(&ticks) == 0 && ticks == start + i);
              uint64_t elapsed = (uint64_t)i * USEC_PER_TICK * 1000;
              int64_t correction = sign * (int64_t)(elapsed < 4000000000 ? elapsed / 2000 : 2000000);
              uint64_t expected = nanoseconds(base) + elapsed + correction;
              assert(clock_timekeeping_get_wall_time(&value) == 0);
              assert(nanoseconds(value) == expected && expected >= previous);
              clock_update_wall_time();
              assert(clock_timekeeping_get_wall_time(&value) == 0);
              assert(nanoseconds(value) == expected);
              previous = expected;
            }
          struct timeval pending;
          assert(clock_probe_test_adjtime(NULL, &pending) == 0);
          assert(pending.tv_sec == 0 && pending.tv_usec == 0);
        }
    }
#endif
  else
    abort();
  return 0;
}
