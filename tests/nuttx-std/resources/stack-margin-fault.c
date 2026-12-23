/* Deliberately change a word in the unused stack margin. The ordinary
 * scheduler check must observe the corruption on the next switch.
 */
#include <nuttx/sched.h>
#include <sched.h>
#include <stdint.h>
#include <unistd.h>

void damage_stack_margin(void)
{
  struct tcb_s *task = nxsched_get_tcb(getpid());
  volatile uint32_t *guard = task->stack_base_ptr;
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
