/* SPDX-License-Identifier: MIT */
/* Measure guest scheduler occupancy using the same monotonic timer as replay.
 * MPS2's optional performance counter is unavailable under QEMU. */
#include <nuttx/clock.h>
#include <nuttx/irq.h>
#include <nuttx/sched.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

static bool measuring;
static bool invalid;
static uint64_t start_us;
static uint64_t switch_us;
static uint64_t idle_us;
static uint64_t fusion_us;

static uint64_t monotonic_us(void)
{
  struct timespec now;
  clock_systime_timespec(&now);
  return (uint64_t)now.tv_sec * 1000000 + now.tv_nsec / 1000;
}

void __real_nxsched_switch_critmon(struct tcb_s *from, struct tcb_s *to);

void __wrap_nxsched_switch_critmon(struct tcb_s *from, struct tcb_s *to)
{
  if (measuring)
    {
      uint64_t now = monotonic_us();
      if (now < switch_us)
        {
          invalid = true;
        }
      else if (from->pid == 0)
        {
          idle_us += now - switch_us;
        }
      else if (strcmp(from->name, "fusion-service") == 0)
        {
          fusion_us += now - switch_us;
        }
      switch_us = now;
    }
  __real_nxsched_switch_critmon(from, to);
}

/* Single-core fixture. The calling task is neither idle nor the fusion worker. */
int replay_cpu_sample(uint64_t values[3])
{
  irqstate_t flags = enter_critical_section();
  uint64_t now = monotonic_us();
  if (!measuring)
    {
      start_us = switch_us = now;
      measuring = true;
    }
  values[0] = now - start_us;
  values[1] = idle_us;
  values[2] = fusion_us;
  bool bad = invalid || now < switch_us;
  leave_critical_section(flags);
  return bad ? -1 : 0;
}
