/* Deliberately change a word in the unused stack margin. The ordinary
 * scheduler check must observe the corruption on the next switch.
 */
#include <nuttx/sched.h>
#include <nuttx/irq.h>
#include <sched.h>
#include <stdint.h>
#include <unistd.h>

void damage_stack_margin(void)
{
  struct tcb_s *task = nxsched_get_tcb(getpid());
  uintptr_t base = (uintptr_t)task->stack_base_ptr;
  volatile uint32_t *guard = (volatile uint32_t *)STACKFRAME_ALIGN_UP(base);

  *guard = 0;
  usleep(100000);
}

int pin_fault_cpu(unsigned int cpu)
{
  cpu_set_t set;
  CPU_ZERO(&set);
  CPU_SET(cpu, &set);
  return sched_setaffinity(0, sizeof(set), &set);
}
