/* SPDX-License-Identifier: MIT */
/* Measure guest scheduler occupancy using the same monotonic timer as replay.
 * MPS2's optional performance counter is unavailable under QEMU. */
#include <nuttx/config.h>
#include <nuttx/clock.h>
#include <nuttx/irq.h>
#include <nuttx/sched.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>
#include "heap_requests.h"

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

/* The shared diagnostic witness counts only the three production workers
 * for this window. Other tasks remain visible in the total heap counter. */
static uint64_t heap_baseline[4];

int replay_heap_begin(void)
{
  if (tracker_heap_request_snapshot() < 0)
    {
      return -1;
    }
  heap_baseline[0] = tracker_heap_requests[TRACKER_IMU_REQUESTS];
  heap_baseline[1] = tracker_heap_requests[TRACKER_GNSS_REQUESTS];
  heap_baseline[2] = tracker_heap_requests[TRACKER_FUSION_REQUESTS];
  heap_baseline[3] = tracker_heap_requests[TRACKER_KERNEL_REQUESTS];
  return 0;
}

int replay_heap_sample(uint64_t values[4])
{
  if (tracker_heap_request_snapshot() < 0)
    {
      return -1;
    }
  values[0] = tracker_heap_requests[TRACKER_IMU_REQUESTS] - heap_baseline[0];
  values[1] = tracker_heap_requests[TRACKER_GNSS_REQUESTS] - heap_baseline[1];
  values[2] = tracker_heap_requests[TRACKER_FUSION_REQUESTS] - heap_baseline[2];
  values[3] = tracker_heap_requests[TRACKER_KERNEL_REQUESTS] - heap_baseline[3];
  return 0;
}
