/* Test-only observation of real NuttX blocked states; no target unwinder. */
#include <nuttx/config.h>
#include <nuttx/irq.h>
#include <nuttx/sched.h>
#include <unistd.h>

#if !defined(CONFIG_BUILD_FLAT) || defined(CONFIG_SMP)
#  error "This stopped-task qualification requires flat single-CPU NuttX"
#endif

int dl_native_tid(void)
{
  return gettid();
}

int dl_waiting(int first, int second)
{
  irqstate_t flags = enter_critical_section();
  struct tcb_s *a = nxsched_get_tcb(first);
  struct tcb_s *b = second ? nxsched_get_tcb(second) : NULL;
  int ready = a && a->task_state == TSTATE_WAIT_SEM &&
              (!second || (b && b->task_state == TSTATE_WAIT_SEM));
  leave_critical_section(flags);
  return ready;
}

void dl_checkpoint(void)
{
  __asm__ __volatile__("" ::: "memory");
}
