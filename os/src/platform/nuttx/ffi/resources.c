/* Mechanical translation of native allocator, stack and task-runtime data.
 * The Rust probe feature is the only consumer of this separate archive object.
 */
#include <nuttx/config.h>
#include <malloc.h>
#include <stdint.h>

#ifdef CONFIG_BUILD_FLAT
#  include <limits.h>
#  include <nuttx/arch.h>
#  include <nuttx/clock.h>
#  include <nuttx/mm/mm.h>
#  include <nuttx/sched.h>
#  include <nuttx/spinlock.h>
#  include <unistd.h>
#endif

#if defined(CONFIG_BUILD_FLAT) && !defined(CONFIG_SMP) && \
    defined(CONFIG_SCHED_CRITMONITOR) && \
    CONFIG_SCHED_CRITMONITOR_MAXTIME_THREAD >= 0 && \
    defined(CONFIG_ARCH_PERF_EVENTS) && \
    defined(CONFIG_PERF_OVERFLOW_CORRECTION) && \
    !defined(CONFIG_ARCH_PERF_EVENTS_USER_ACCESS)
#  define TASK_CPU_AVAILABLE
#endif

static void heap_fields(struct mallinfo info, int64_t values[5])
{
  values[0] = info.arena;
  values[1] = info.uordblks;
  values[2] = info.fordblks;
  values[3] = info.mxordblk;
  values[4] = info.usmblks;
}

int execution_resource_snapshot(int64_t heap[5], int64_t kernel_heap[5],
                                uint64_t stack[2], int64_t cpu[4])
{
  int available = 0;
  heap_fields(mallinfo(), heap);

#if defined(CONFIG_BUILD_FLAT) && defined(CONFIG_MM_KERNEL_HEAP)
  heap_fields(kmm_mallinfo(), kernel_heap);
  available |= 4;
#else
  (void)kernel_heap;
#endif

#if defined(CONFIG_BUILD_FLAT) && \
    (defined(CONFIG_STACK_COLORATION) || defined(TASK_CPU_AVAILABLE))
  struct tcb_s *tcb = nxsched_get_tcb(gettid());
  if (tcb == NULL)
    {
      return -1;
    }
#endif

#if defined(CONFIG_BUILD_FLAT) && defined(CONFIG_STACK_COLORATION)
  stack[0] = tcb->adj_stack_size;
  stack[1] = up_check_tcbstack(tcb, tcb->adj_stack_size);
  available |= 1;
#else
  (void)stack;
#endif

#ifdef TASK_CPU_AVAILABLE
  /* ESP32-S3's counter is per CPU. Admit only UP with overflow correction,
   * whose 64-bit clock_t extends the 32-bit hardware count across wraps.
   * CLOCK_THREAD_CPUTIME_ID omits the current slice in this pinned NuttX.
   */
  unsigned long frequency = perf_getfreq();
  if (sizeof(clock_t) >= sizeof(int64_t) && frequency != 0 &&
      frequency != ULONG_MAX)
    {
      struct timespec elapsed;
      struct timespec sampled_at;
      irqstate_t flags = enter_critical_section();
      clock_t now = perf_gettime();
      clock_t start = tcb->run_start;
      clock_t charged = tcb->run_time;
      leave_critical_section(flags);

      if (start < 0 || now < start || charged < 0 ||
          charged > INT64_MAX - (now - start))
        {
          return -1;
        }

      /* Match the counter to its native conversion, not an assumed CPU Hz. */
      perf_convert(charged + (now - start), &elapsed);
      perf_convert(now, &sampled_at);
      cpu[0] = elapsed.tv_sec;
      cpu[1] = elapsed.tv_nsec;
      cpu[2] = sampled_at.tv_sec;
      cpu[3] = sampled_at.tv_nsec;
      available |= 2;
    }
#else
  (void)cpu;
#endif

  return available;
}
